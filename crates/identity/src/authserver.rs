//! The authserver calls behind signup (Django's `register_helper`): tokens
//! for a new account, and the profile behind a Google `tempToken`.
//!
//! | Call | Authserver path | Sent |
//! |---|---|---|
//! | [`token_for_password`] | `/api/v1/auth/user-authentication/` | form `emailOrMuid`, `password` |
//! | [`token_for_user`] | `/api/v1/auth/token-verification/{id}/` | `protectionKey` header |
//! | [`google_profile`] | `/api/v1/auth/google/verify-temp-token/` | form `tempToken`, `protectionKey` header |
//!
//! An answer counts only when its status is below 400, its JSON says
//! `statusCode: 200` and its `response` is an object, as Django checked
//! (Django crashed on a `response` that was not one). A refusal's text is
//! the first general message, never the envelope itself: Django showed the
//! user `{'general': [...]}` (W2-REG-7).
//!
//! `token_for_user` mints tokens for any user id to whoever holds the key
//! (W2-REG-31): signup calls it only for the account it just created, or a
//! password-less one whose address Google has just confirmed.

use std::time::Duration;

use platform::Core;
use platform::request_id::{self, RequestId};
use serde_json::{Map, Value};

/// No answer from the authserver.
pub const UNAVAILABLE: &str = "Auth service is temporarily unavailable. Please try again.";
/// An answer that is not the authserver's envelope.
pub const UNEXPECTED: &str = "Auth service returned an unexpected error. Please try again.";
/// A refused Google `tempToken` without a message of its own.
pub const GOOGLE_REFUSED: &str = "Invalid or expired Google session. Please sign in with Google again.";
/// A Google profile without an address.
pub const GOOGLE_NO_EMAIL: &str = "Google verification returned no email.";

/// Django's `(3, 10)`: three seconds to connect, ten to read.
const TIMEOUT: Duration = Duration::from_secs(13);

/// The authserver's `response` for a token call: `accessToken`,
/// `refreshToken` and whatever else it sends.
pub type Tokens = Map<String, Value>;

/// What the authserver read from a Google `tempToken`.
#[derive(Debug, PartialEq, Eq)]
pub struct GoogleProfile {
    /// The address, as sent.
    pub email: String,
    /// `fullName`, when it is text.
    pub full_name: Option<String>,
    /// Whether the authserver checked Google's `email_verified` (spec A
    /// §3.3): only `true` itself counts.
    pub email_verified: bool,
}

/// The first general message of an authserver envelope's `message`: the
/// text itself, or the first item of its `general`.
///
/// ```
/// use identity::authserver::message_text;
/// use serde_json::json;
/// assert_eq!(message_text(&json!({"message": {"general": ["Nope", "x"]}})), Some("Nope".into()));
/// assert_eq!(message_text(&json!({"message": {"general": "Gone"}})), Some("Gone".into()));
/// assert_eq!(message_text(&json!({"message": "Plain"})), Some("Plain".into()));
/// assert_eq!(message_text(&json!({"message": {"general": [7]}})), Some("7".into()));
/// for none in [json!({}), json!({"message": ""}), json!({"message": {"general": []}}), json!({"message": [1]})] {
///     assert_eq!(message_text(&none), None);
/// }
/// ```
pub fn message_text(body: &Value) -> Option<String> {
    match body.get("message")? {
        Value::Object(m) => crate::first_text(m.get("general")?),
        text @ Value::String(_) => crate::first_text(text),
        _ => None,
    }
}

/// The `response` object of a granted answer, or the text to show: the
/// authserver's own message, else `failure`; [`UNEXPECTED`] for a body
/// that is not an envelope.
///
/// ```
/// use identity::authserver::{UNEXPECTED, issued};
/// use serde_json::json;
/// let ok = json!({"statusCode": 200, "response": {"accessToken": "a"}});
/// assert_eq!(issued(200, Some(&ok), "f").unwrap()["accessToken"], "a");
/// let no = json!({"statusCode": 400, "message": {"general": ["Invalid credentials"]}});
/// assert_eq!(issued(400, Some(&no), "f"), Err("Invalid credentials".into()));
/// assert_eq!(issued(200, Some(&json!({"statusCode": 401})), "f"), Err("f".into()), "the JSON's code counts");
/// assert_eq!(issued(500, Some(&ok), "f"), Err("f".into()), "and so does the status");
/// assert_eq!(issued(200, None, "f"), Err(UNEXPECTED.into()));
/// assert_eq!(issued(200, Some(&json!([1])), "f"), Err(UNEXPECTED.into()));
/// assert_eq!(issued(200, Some(&json!({"statusCode": 200, "response": null})), "f"), Err(UNEXPECTED.into()));
/// ```
///
/// # Errors
/// The text for the caller's general message.
pub fn issued(status: u16, body: Option<&Value>, failure: &str) -> Result<Tokens, String> {
    let Some(body) = body.filter(|b| b.is_object()) else { return Err(UNEXPECTED.to_owned()) };
    if status >= 400 || body.get("statusCode").and_then(Value::as_f64) != Some(200.0) {
        return Err(message_text(body).unwrap_or_else(|| failure.to_owned()));
    }
    match body.get("response") {
        Some(Value::Object(tokens)) => Ok(tokens.clone()),
        _ => Err(UNEXPECTED.to_owned()),
    }
}

/// The profile in a granted Google answer's `response`.
///
/// ```
/// use identity::authserver::{GOOGLE_NO_EMAIL, profile};
/// use serde_json::json;
/// let p = profile(json!({"email": "A@x.org", "fullName": "Asha", "email_verified": true}).as_object().unwrap()).unwrap();
/// assert_eq!((p.email.as_str(), p.full_name.as_deref(), p.email_verified), ("A@x.org", Some("Asha"), true));
/// let p = profile(json!({"email": "a@x.org", "email_verified": "true"}).as_object().unwrap()).unwrap();
/// assert_eq!((p.full_name, p.email_verified), (None, false), "only true itself is a claim");
/// for bad in [json!({}), json!({"email": ""}), json!({"email": 5})] {
///     assert_eq!(profile(bad.as_object().unwrap()), Err(GOOGLE_NO_EMAIL.into()));
/// }
/// ```
///
/// # Errors
/// [`GOOGLE_NO_EMAIL`] when the address is missing, empty or not text.
pub fn profile(data: &Map<String, Value>) -> Result<GoogleProfile, String> {
    let email = data.get("email").and_then(Value::as_str).filter(|e| !e.is_empty());
    let Some(email) = email else { return Err(GOOGLE_NO_EMAIL.to_owned()) };
    Ok(GoogleProfile {
        email: email.to_owned(),
        full_name: data.get("fullName").and_then(Value::as_str).map(str::to_owned),
        email_verified: data.get("email_verified") == Some(&Value::Bool(true)),
    })
}

/// One POST to the authserver: its status and JSON body (`None` when the
/// body is not JSON), or [`UNAVAILABLE`].
async fn post(
    core: &Core,
    rid: &RequestId,
    path: &str,
    form: &[(&str, &str)],
    keyed: bool,
) -> Result<(u16, Option<Value>), String> {
    let mut req = core
        .http
        .post(format!("{}{path}", core.settings.auth_domain))
        .header(request_id::HEADER, rid.header_value())
        .timeout(TIMEOUT);
    if keyed {
        let Some(key) = &core.settings.protected_api_key else {
            tracing::error!(path, "PROTECTED_API_KEY is not set");
            return Err(UNAVAILABLE.to_owned());
        };
        req = req.header("protectionKey", key.expose());
    }
    if !form.is_empty() {
        let body = form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
        req = req.header("content-type", "application/x-www-form-urlencoded").body(body);
    }
    let unavailable = |err: reqwest::Error| {
        tracing::warn!(error = %err, path, "authserver unreachable");
        UNAVAILABLE.to_owned()
    };
    let res = req.send().await.map_err(unavailable)?;
    let status = res.status().as_u16();
    let bytes = res.bytes().await.map_err(unavailable)?;
    let json = serde_json::from_slice(&bytes).ok();
    if status >= 400 || json.is_none() {
        tracing::warn!(status, path, json = json.is_some(), "authserver refused");
    }
    Ok((status, json))
}

/// Tokens for the account `muid` with `password` (the classic signup).
///
/// # Errors
/// The text for the caller's general message.
pub async fn token_for_password(core: &Core, rid: &RequestId, muid: &str, password: &str) -> Result<Tokens, String> {
    let form = [("emailOrMuid", muid), ("password", password)];
    let (status, body) = post(core, rid, "/api/v1/auth/user-authentication/", &form, false).await?;
    issued(status, body.as_ref(), UNEXPECTED)
}

/// Tokens for the account `user_id`, which has no password (a Google
/// signup).
///
/// # Errors
/// The text for the caller's general message.
pub async fn token_for_user(core: &Core, rid: &RequestId, user_id: &str) -> Result<Tokens, String> {
    let path = format!("/api/v1/auth/token-verification/{user_id}/");
    let (status, body) = post(core, rid, &path, &[], true).await?;
    issued(status, body.as_ref(), UNEXPECTED)
}

/// The Google profile behind `temp_token`, which the authserver accepts
/// once.
///
/// # Errors
/// The text for the caller's general message.
pub async fn google_profile(core: &Core, rid: &RequestId, temp_token: &str) -> Result<GoogleProfile, String> {
    let form = [("tempToken", temp_token)];
    let (status, body) = post(core, rid, "/api/v1/auth/google/verify-temp-token/", &form, true).await?;
    profile(&issued(status, body.as_ref(), GOOGLE_REFUSED)?)
}
