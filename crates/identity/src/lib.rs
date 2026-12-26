//! Login proxies (`/api/v1/auth/...`), all public: the caller has no
//! access token yet. Each forwards one field set to the authserver and
//! wraps its answer in the μLearn envelope. The password-reset routes of
//! `dashboard/user/` are in [`reset`]; the token calls behind signup in
//! [`authserver`].
//!
//! | Route | Authserver path | Body read |
//! |---|---|---|
//! | `user-authentication/` | `/api/v1/auth/user-authentication/` | `emailOrMuid`, `password` |
//! | `google-mobile/` | `/api/v1/auth/google-mobile/` | `id_token` or `idToken` |
//! | `apple-mobile/` | `/api/v1/auth/apple-mobile/` | `identity_token` or `identityToken`, `email` |
//! | `refresh-token/` | `/api/v1/auth/get-access-token/` | `refreshToken` or `refresh_token` |
//!
//! Upstream answers are trusted only when they are JSON objects; anything
//! else is the route's failure message (Django's rules, kept as they are).
//! The connect timeout is 5 s and the whole call 30 s. Each call carries the
//! request's `x-request-id`, so the authserver's logs can be matched to ours.
//!
//! Password logins have a per-client limit ([`LOGIN_RATE`], W5-KKM-5),
//! shared by every route that checks a password: [`IdentityState::login`]
//! is handed to the KKEM login as well.
#![forbid(unsafe_code)]

pub mod authserver;
pub mod reset;

use axum::Router;
use axum::extract::{FromRef, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::post;
use bytes::Bytes;
use platform::client_ip::ClientIp;
use platform::envelope::{self, Message};
use platform::form::Body;
use platform::request_id::{self, RequestId};
use platform::throttle::{Limiter, Rate};
use platform::{ApiError, ApiResult, Core};
use serde_json::{Map, Value};

/// Message for an unreachable authserver or a non-JSON answer.
pub const SERVER_ERROR: &str = "Authentication server error. Please try again.";

/// Password logins per client address, before the throttle factor
/// (W5-KKM-5). The authserver only locks an account after failed attempts
/// and sees every login from the backend's address, so this limit is the
/// only one per client. It is generous enough for a campus behind one
/// address.
pub const LOGIN_RATE: Rate = Rate::per_minute(60);

/// State of the login proxies.
#[derive(Clone)]
pub struct IdentityState {
    /// Shared dependencies.
    pub core: Core,
    /// Password logins per client address ([`LOGIN_RATE`]); clones share
    /// the counters, so every password route draws on one budget.
    pub login: Limiter,
}

impl IdentityState {
    /// The state over `core`, its limit scaled by the throttle factor.
    pub fn new(core: Core) -> Self {
        let login = Limiter::new("password_login", LOGIN_RATE.times(core.settings.throttle_factor));
        Self { core, login }
    }
}

impl FromRef<IdentityState> for Core {
    fn from_ref(state: &IdentityState) -> Self {
        state.core.clone()
    }
}

/// What the authserver said, reduced to the envelope Django sent.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Success with the upstream `response` value.
    Granted(Value),
    /// Failure with this general message.
    Refused(String),
}

/// Applies Django's rules to an upstream status and JSON body.
///
/// ```
/// use identity::{interpret, Outcome};
/// use serde_json::json;
/// let ok = interpret(200, Some(json!({"hasError": false, "response": {"accessToken": "t"}})), "Authentication failed");
/// assert_eq!(ok, Outcome::Granted(json!({"accessToken": "t"})));
/// let no = interpret(400, Some(json!({"message": {"general": ["Invalid credentials"]}})), "Authentication failed");
/// assert_eq!(no, Outcome::Refused("Invalid credentials".into()));
/// assert_eq!(interpret(200, Some(json!([1])), "Authentication failed"), Outcome::Refused("Authentication failed".into()));
/// ```
pub fn interpret(status: u16, body: Option<Value>, failure: &str) -> Outcome {
    let Some(Value::Object(data)) = body else { return Outcome::Refused(failure.to_owned()) };
    if data.get("hasError").is_some_and(platform::py::truthy) || status >= 400 {
        let general = data.get("message").and_then(Value::as_object).and_then(|m| m.get("general"));
        return Outcome::Refused(general.and_then(first_text).unwrap_or_else(|| failure.to_owned()));
    }
    Outcome::Granted(data.get("response").cloned().unwrap_or(Value::Null))
}

/// The text of an envelope's `general`: its first item (as JSON when not
/// text), or itself when it is non-empty text.
fn first_text(general: &Value) -> Option<String> {
    match general {
        Value::Array(items) => items.first().map(|first| match first {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        }),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

async fn forward(
    core: &Core,
    rid: &RequestId,
    path: &str,
    payload: Value,
    failure: &str,
    success: Option<&str>,
) -> ApiResult<Response> {
    let url = format!("{}{path}", core.settings.auth_domain);
    let sent = core.http.post(url).header(request_id::HEADER, rid.header_value()).json(&payload).send().await;
    let reply = match sent {
        Ok(r) => r,
        Err(e) if e.is_timeout() => return Err(ApiError::bad("Authentication server timeout")),
        Err(e) => {
            tracing::warn!(error = %e, path, "authserver unreachable");
            return Err(ApiError::bad(SERVER_ERROR));
        }
    };
    let status = reply.status().as_u16();
    let body = match reply.bytes().await {
        Ok(b) => b,
        Err(e) if e.is_timeout() => return Err(ApiError::bad("Authentication server timeout")),
        Err(_) => return Err(ApiError::bad(SERVER_ERROR)),
    };
    let Ok(json) = serde_json::from_slice::<Value>(&body) else {
        tracing::warn!(status, path, "authserver answered with a non-JSON body");
        return Err(ApiError::bad(SERVER_ERROR));
    };
    match interpret(status, Some(json), failure) {
        Outcome::Refused(text) => Err(ApiError::bad(text)),
        Outcome::Granted(response) => Ok(match success {
            Some(text) => envelope::ok_with(&Message::general(text), &response),
            None => envelope::ok(&response),
        }),
    }
}

fn first_truthy<'a>(body: &'a Body, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| body.truthy(k))
}

fn payload(pairs: &[(&str, &Value)]) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert((*k).to_owned(), (*v).clone());
    }
    Value::Object(m)
}

/// `POST user-authentication/`, under the per-client login limit.
pub async fn user_authentication(
    State(st): State<IdentityState>,
    ClientIp(ip): ClientIp,
    rid: RequestId,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    st.login.check(&ip.to_string())?;
    let core = st.core;
    let body = Body::parse(&headers, &body)?;
    let (Some(email), Some(password)) = (body.truthy("emailOrMuid"), body.truthy("password")) else {
        return Err(ApiError::bad("Email and password are required"));
    };
    let p = payload(&[("emailOrMuid", email), ("password", password)]);
    forward(&core, &rid, "/api/v1/auth/user-authentication/", p, "Authentication failed", Some("Access Granted")).await
}

/// `POST google-mobile/`.
pub async fn google_mobile(
    State(core): State<Core>,
    rid: RequestId,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    let token = first_truthy(&body, &["id_token", "idToken"]).ok_or_else(|| ApiError::bad("ID token is required"))?;
    let p = payload(&[("id_token", token)]);
    forward(&core, &rid, "/api/v1/auth/google-mobile/", p, "Authentication failed", Some("Access Granted")).await
}

/// `POST apple-mobile/`.
pub async fn apple_mobile(
    State(core): State<Core>,
    rid: RequestId,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    let token = first_truthy(&body, &["identity_token", "identityToken"])
        .ok_or_else(|| ApiError::bad("Identity token is required"))?;
    let mut pairs = vec![("identity_token", token)];
    if let Some(email) = body.truthy("email") {
        pairs.push(("email", email));
    }
    forward(&core, &rid, "/api/v1/auth/apple-mobile/", payload(&pairs), "Authentication failed", Some("Access Granted"))
        .await
}

/// `POST refresh-token/`.
pub async fn refresh_token(
    State(core): State<Core>,
    rid: RequestId,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    let token = first_truthy(&body, &["refreshToken", "refresh_token"])
        .ok_or_else(|| ApiError::bad("Refresh token is required"))?;
    forward(
        &core,
        &rid,
        "/api/v1/auth/get-access-token/",
        payload(&[("refreshToken", token)]),
        "Token refresh failed",
        None,
    )
    .await
}

/// Every login proxy route.
pub fn router(state: IdentityState) -> Router {
    let core = state.core.clone();
    Router::new()
        .route("/api/v1/auth/user-authentication/", post(user_authentication))
        .route("/api/v1/auth/google-mobile/", post(google_mobile))
        .route("/api/v1/auth/apple-mobile/", post(apple_mobile))
        .route("/api/v1/auth/refresh-token/", post(refresh_token))
        .with_state(state)
        .merge(reset::router(core))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn error_status_without_message_uses_failure_text() {
        assert_eq!(
            interpret(502, Some(json!({})), "Token refresh failed"),
            Outcome::Refused("Token refresh failed".into())
        );
        assert_eq!(
            interpret(200, Some(json!({"hasError": true, "message": {"general": "Nope"}})), "x"),
            Outcome::Refused("Nope".into())
        );
        assert_eq!(interpret(200, None, "x"), Outcome::Refused("x".into()));
        assert_eq!(interpret(200, Some(json!({"response": null})), "x"), Outcome::Granted(Value::Null));
    }

    #[test]
    fn first_text_reads_a_list_or_text() {
        assert_eq!(first_text(&json!(["a", "b"])), Some("a".into()));
        assert_eq!(first_text(&json!([{"x": 1}])), Some(r#"{"x":1}"#.into()));
        assert_eq!(first_text(&json!("Gone")), Some("Gone".into()));
        for none in [json!([]), json!(""), json!(5), json!(null)] {
            assert_eq!(first_text(&none), None);
        }
    }

    #[test]
    fn first_truthy_skips_empty_values() {
        let b = Body::from_json(json!({"id_token": "", "idToken": "abc"}).as_object().unwrap().clone());
        assert_eq!(first_truthy(&b, &["id_token", "idToken"]), Some(&json!("abc")));
    }
}
