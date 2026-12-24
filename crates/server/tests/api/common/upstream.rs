//! A fake authserver (logins, signup tokens, Google temp tokens), Discord
//! webhook and Discord OAuth token endpoint on an ephemeral port.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

/// A fake authserver and Discord webhook on an ephemeral port.
#[derive(Clone)]
pub struct Upstream {
    pub url: String,
    pub hooks: Arc<Mutex<Vec<String>>>,
    hook_calls: Arc<AtomicUsize>,
    refuse_tokens: Arc<AtomicBool>,
}

#[derive(Clone)]
struct UpstreamState {
    hooks: Arc<Mutex<Vec<String>>>,
    hook_calls: Arc<AtomicUsize>,
    refuse_tokens: Arc<AtomicBool>,
}

/// The `protectionKey` the test app sends to the authserver's internal routes.
pub const PROTECTION_KEY: &str = "test-protection-key";

/// A body as the authserver (DRF) parses it: by its content type, JSON or
/// a form; anything else is no fields.
fn fields(headers: &HeaderMap, body: &str) -> Value {
    let kind = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default();
    if kind.starts_with("application/json") {
        serde_json::from_str(body).unwrap_or_default()
    } else if kind.starts_with("application/x-www-form-urlencoded") {
        Value::Object(form_urlencoded::parse(body.as_bytes()).map(|(k, v)| (k.into_owned(), json!(v))).collect())
    } else {
        json!({})
    }
}

fn refusal(status: StatusCode, text: &str) -> Response {
    let body = json!({"hasError": true, "statusCode": status.as_u16(), "message": {"general": [text]}});
    (status, Json(body)).into_response()
}

/// Whether `headers` carry the test [`PROTECTION_KEY`].
fn keyed(headers: &HeaderMap) -> bool {
    headers.get("protectionKey").and_then(|v| v.to_str().ok()) == Some(PROTECTION_KEY)
}

fn tokens(s: &UpstreamState, who: &str, forwarded: &Value) -> Response {
    if s.refuse_tokens.load(Ordering::SeqCst) {
        return refusal(StatusCode::SERVICE_UNAVAILABLE, "Token service down");
    }
    Json(json!({
        "hasError": false, "statusCode": 200, "message": {"general": []},
        "response": {"accessToken": format!("access-{who}"), "refreshToken": format!("refresh-{who}"), "forwarded": forwarded},
    }))
    .into_response()
}

/// Logins of the proxy tests by address, and signup's login by muid:
/// granted unless [`Upstream::refuse_tokens`] is on.
async fn fake_login(State(s): State<UpstreamState>, headers: HeaderMap, body: String) -> Response {
    let body = fields(&headers, &body);
    if let Some(muid) = body["emailOrMuid"].as_str().filter(|m| m.ends_with("@mulearn")) {
        return tokens(&s, muid, &body);
    }
    match body["emailOrMuid"].as_str() {
        Some("ok@mulearn.test") => Json(json!({
            "hasError": false, "statusCode": 200, "message": {"general": ["Login successful"]},
            "response": {"accessToken": "access-t", "refreshToken": "refresh-t", "forwarded": body},
        }))
        .into_response(),
        Some("html@mulearn.test") => (StatusCode::BAD_GATEWAY, "<html>bad gateway</html>").into_response(),
        Some("list@mulearn.test") => Json(json!([1, 2])).into_response(),
        Some("plain@mulearn.test") => (StatusCode::UNAUTHORIZED, Json(json!({"hasError": true}))).into_response(),
        _ => (
            StatusCode::BAD_REQUEST,
            Json(json!({"hasError": true, "statusCode": 400, "message": {"general": ["Invalid credentials"]}})),
        )
            .into_response(),
    }
}

/// Tokens for a user id: the internal route that needs the key.
async fn fake_token_for_user(State(s): State<UpstreamState>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    if !keyed(&headers) {
        return refusal(StatusCode::FORBIDDEN, "Invalid protection key");
    }
    tokens(&s, &id, &json!({}))
}

/// A Google `tempToken`: JSON text of the profile to answer with, or
/// `expired` (refused), `bare-refusal` (refused without a message) or
/// `html` (not JSON).
async fn fake_google(headers: HeaderMap, body: String) -> Response {
    if !keyed(&headers) {
        return refusal(StatusCode::FORBIDDEN, "Invalid protection key");
    }
    let token = fields(&headers, &body)["tempToken"].as_str().unwrap_or_default().to_owned();
    match token.as_str() {
        "expired" => refusal(StatusCode::BAD_REQUEST, "Google session expired"),
        "bare-refusal" => (StatusCode::BAD_REQUEST, Json(json!({"hasError": true, "statusCode": 400}))).into_response(),
        "html" => (StatusCode::BAD_GATEWAY, "<html>bad gateway</html>").into_response(),
        profile => Json(json!({
            "hasError": false, "statusCode": 200, "message": {"general": []},
            "response": serde_json::from_str::<Value>(profile).unwrap_or_default(),
        }))
        .into_response(),
    }
}

async fn fake_echo(headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
    let rid = headers.get("x-request-id").and_then(|v| v.to_str().ok());
    Json(json!({"hasError": false, "statusCode": 200, "message": {"general": []},
                "response": {"forwarded": body, "requestId": rid}}))
}

/// The test Discord app's client id.
pub const DISCORD_CLIENT: &str = "test-discord-client";

/// Discord's code exchange. The code picks the answer; a good one gets a
/// token that spells out the form it came with, so tests can check it.
async fn fake_discord_token(body: String) -> Response {
    let form: std::collections::HashMap<String, String> =
        form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    let field = |k: &str| form.get(k).cloned().unwrap_or_default();
    match field("code").as_str() {
        // A refusal that still names a token: only the status refuses it.
        "refused" => (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant", "access_token": "not-granted"})))
            .into_response(),
        "html" => "<html>ok</html>".into_response(),
        "tokenless" => Json(json!({"token_type": "Bearer"})).into_response(),
        "empty" => Json(json!({"access_token": "", "token_type": "Bearer"})).into_response(),
        code => {
            let token = ["client_id", "client_secret", "grant_type", "redirect_uri"].map(field).join("|");
            Json(json!({"access_token": format!("{token}|{code}"), "token_type": "Bearer"})).into_response()
        }
    }
}

/// GTA Sandshore's college counts.
async fn fake_rank() -> Json<Value> {
    Json(json!({"CET Trivandrum": 2, "MEC": 1, "cettrivandrum": "3"}))
}

/// The first delivery is throttled (429 + Retry-After) to exercise the retry.
async fn fake_hook(State(s): State<UpstreamState>, Json(body): Json<Value>) -> Response {
    if s.hook_calls.fetch_add(1, Ordering::SeqCst) == 0 {
        return (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "0.01")]).into_response();
    }
    s.hooks.lock().unwrap().push(body["content"].as_str().unwrap_or_default().to_owned());
    StatusCode::NO_CONTENT.into_response()
}

impl Upstream {
    pub(super) async fn start() -> Self {
        let state = UpstreamState { hooks: Arc::default(), hook_calls: Arc::default(), refuse_tokens: Arc::default() };
        let app = Router::new()
            .route("/api/v1/auth/user-authentication/", post(fake_login))
            .route("/api/v1/auth/google-mobile/", post(fake_echo))
            .route("/api/v1/auth/apple-mobile/", post(fake_echo))
            .route("/api/v1/auth/get-access-token/", post(fake_echo))
            .route("/api/v1/auth/token-verification/{id}/", post(fake_token_for_user))
            .route("/api/v1/auth/google/verify-temp-token/", post(fake_google))
            .route("/webhook", post(fake_hook))
            .route("/rank", axum::routing::get(fake_rank))
            .route("/discord/oauth2/token", post(fake_discord_token))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, hooks: state.hooks, hook_calls: state.hook_calls, refuse_tokens: state.refuse_tokens }
    }

    /// From now on, every token call of this app's authserver fails.
    pub fn refuse_tokens(&self) {
        self.refuse_tokens.store(true, Ordering::SeqCst);
    }

    /// Waits up to 5 s for a webhook message equal to `text`.
    pub async fn wait_for_hook(&self, text: &str) {
        for _ in 0..100 {
            if self.hooks.lock().unwrap().iter().any(|h| h == text) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "webhook {text:?} not delivered; got {:?} after {} calls",
            self.hooks.lock().unwrap(),
            self.hook_calls.load(Ordering::SeqCst)
        );
    }
}
