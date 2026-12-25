//! Firebase Cloud Messaging (HTTP v1): Django's `api/push/fcm.py`, which
//! sends through `firebase_admin`.
//!
//! `FIREBASE_CREDENTIALS` is the service-account JSON text or a path to it.
//! It is read on the first send, never at startup, and neither it nor the
//! access token is ever logged. A send signs a token request with the
//! account's key (RS256), keeps the access token until a minute before it
//! expires, and sends one request per device token, all at once (as
//! `send_each_for_multicast`). The FCM origin is a setting and the token
//! endpoint is the account's own `token_uri`, so tests send to a local fake.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, OnceCell};

use crate::config::{Secret, Settings};

/// FCM takes at most this many tokens per multicast call.
pub const MAX_TOKENS_PER_CALL: usize = 500;
/// Error codes after which a token never works again.
pub const DEAD_CODES: [&str; 4] = ["UNREGISTERED", "NOT_FOUND", "INVALID_ARGUMENT", "SENDER_ID_MISMATCH"];
/// The OAuth scope a send needs.
pub const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
/// Google's token endpoint, when the account names none.
pub const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
/// The FCM error detail that carries its own code.
const FCM_ERROR: &str = "type.googleapis.com/google.firebase.fcm.v1.FcmError";

/// One token's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenResult {
    /// The device token.
    pub token: String,
    /// Accepted by FCM.
    pub ok: bool,
    /// FCM's error code, upper case.
    pub error_code: Option<String>,
}

impl TokenResult {
    /// Whether the token will never work again.
    ///
    /// ```
    /// use platform::fcm::TokenResult;
    /// let r = |code: &str| TokenResult { token: "t".into(), ok: false, error_code: Some(code.into()) };
    /// assert!(r("UNREGISTERED").dead() && !r("UNAVAILABLE").dead());
    /// assert!(!TokenResult { token: "t".into(), ok: true, error_code: None }.dead());
    /// ```
    #[must_use]
    pub fn dead(&self) -> bool {
        !self.ok && self.error_code.as_deref().is_some_and(|c| DEAD_CODES.contains(&c))
    }
}

/// Why a whole call failed (the caller marks every token `CALL_FAILED`).
#[derive(Debug, thiserror::Error)]
pub enum FcmError {
    /// No credentials, or they cannot be read (never their content).
    #[error("FCM credentials: {0}")]
    Credentials(&'static str),
    /// The token request failed.
    #[error("FCM token request: {0}")]
    Token(String),
    /// More than [`MAX_TOKENS_PER_CALL`] tokens.
    #[error("at most {MAX_TOKENS_PER_CALL} tokens per call")]
    TooMany,
}

/// The service account a send signs with.
struct Account {
    email: String,
    project_id: String,
    token_uri: String,
    key: RsaKeyPair,
}

/// The DER bytes of a PEM block (`-----BEGIN PRIVATE KEY-----`).
///
/// ```
/// let pem = "-----BEGIN PRIVATE KEY-----\nAAEC\nAw==\n-----END PRIVATE KEY-----\n";
/// assert_eq!(platform::fcm::pem_der(pem), Some(vec![0, 1, 2, 3]));
/// assert_eq!(platform::fcm::pem_der("not a key"), None);
/// ```
#[must_use]
pub fn pem_der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
    if body.is_empty() {
        return None;
    }
    STANDARD.decode(body).ok()
}

/// The account in the service-account JSON `text`.
fn parse_account(text: &str) -> Result<Account, FcmError> {
    let v: Value = serde_json::from_str(text).map_err(|_| FcmError::Credentials("not JSON"))?;
    let field = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let der = field("private_key").and_then(|k| pem_der(&k)).ok_or(FcmError::Credentials("no private key"))?;
    Ok(Account {
        email: field("client_email").ok_or(FcmError::Credentials("no client_email"))?,
        project_id: field("project_id").ok_or(FcmError::Credentials("no project_id"))?,
        token_uri: field("token_uri").unwrap_or_else(|| TOKEN_URI.to_owned()),
        key: RsaKeyPair::from_pkcs8(&der).map_err(|_| FcmError::Credentials("unreadable private key"))?,
    })
}

/// The signed token request (`urn:ietf:params:oauth:grant-type:jwt-bearer`)
/// of `email` for `aud`, issued at `iat` (Unix seconds), valid an hour.
fn assertion(email: &str, aud: &str, iat: i64, key: &RsaKeyPair) -> Result<String, FcmError> {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = json!({"iss": email, "scope": SCOPE, "aud": aud, "iat": iat, "exp": iat + 3600});
    let signed = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
    let mut sig = vec![0; key.public_modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signed.as_bytes(), &mut sig)
        .map_err(|_| FcmError::Credentials("signing failed"))?;
    Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(sig)))
}

/// The code `firebase_admin` reports for a failed send, as Django's
/// `_error_code` reads it: the FCM detail for an unregistered token or a
/// sender mismatch, else the error's status, else the HTTP status's code.
///
/// ```
/// use platform::fcm::error_code;
/// use serde_json::json;
/// let gone = json!({"error": {"status": "NOT_FOUND", "details": [
///     {"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": "UNREGISTERED"}]}});
/// assert_eq!(error_code(404, &gone), "UNREGISTERED");
/// assert_eq!(error_code(503, &json!({"error": {"status": "unavailable"}})), "UNAVAILABLE");
/// assert_eq!(error_code(429, &json!("busy")), "RESOURCE_EXHAUSTED");
/// assert_eq!(error_code(418, &json!({})), "UNKNOWN");
/// ```
#[must_use]
pub fn error_code(status: u16, body: &Value) -> String {
    let err = &body["error"];
    let fcm = err["details"].as_array().into_iter().flatten().filter(|d| d["@type"] == FCM_ERROR);
    for detail in fcm {
        if let Some(code @ ("UNREGISTERED" | "SENDER_ID_MISMATCH")) = detail["errorCode"].as_str() {
            return code.to_owned();
        }
    }
    if let Some(code) = err["status"].as_str().filter(|s| !s.is_empty()) {
        return code.to_ascii_uppercase();
    }
    let code = match status {
        400 => "INVALID_ARGUMENT",
        401 => "UNAUTHENTICATED",
        403 => "PERMISSION_DENIED",
        404 => "NOT_FOUND",
        409 => "CONFLICT",
        412 => "FAILED_PRECONDITION",
        429 => "RESOURCE_EXHAUSTED",
        500 => "INTERNAL",
        503 => "UNAVAILABLE",
        _ => "UNKNOWN",
    };
    code.to_owned()
}

/// The message to one token, as Django's `MulticastMessage` encodes it:
/// `data` values are text and `None` values are left out.
///
/// ```
/// let data: serde_json::Map<_, _> = serde_json::from_str(r#"{"route": "/tasks", "n": 2, "x": null}"#).unwrap();
/// let m = platform::fcm::message("tok", "Hi", "There", &data);
/// assert_eq!(m["message"]["data"].to_string(), r#"{"route":"/tasks","n":"2"}"#);
/// assert_eq!(m["message"]["android"]["notification"]["channel_id"], "mulearn_default");
/// ```
#[must_use]
pub fn message(token: &str, title: &str, body: &str, data: &Map<String, Value>) -> Value {
    let data: Map<String, Value> =
        data.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), json!(crate::py::to_str(v)))).collect();
    json!({"message": {
        "token": token,
        "notification": {"title": title, "body": body},
        "data": data,
        "android": {"priority": "high", "notification": {
            "channel_id": "mulearn_default", "click_action": "FLUTTER_NOTIFICATION_CLICK"}},
        "apns": {"payload": {"aps": {"sound": "default"}}},
    }})
}

/// The code of a send that got no answer (`firebase_admin`'s mapping of
/// `requests` errors).
fn transport_code(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "DEADLINE_EXCEEDED"
    } else if err.is_connect() {
        "UNAVAILABLE"
    } else {
        "UNKNOWN"
    }
}

/// An FCM client. Cheap to share.
pub struct Fcm {
    http: reqwest::Client,
    source: Option<Secret>,
    base: String,
    account: OnceCell<Arc<Account>>,
    token: Mutex<Option<(String, Instant)>>,
}

impl Fcm {
    /// A client for the configured credentials and origins.
    #[must_use]
    pub fn new(settings: &Settings, http: reqwest::Client) -> Self {
        Self {
            http,
            source: settings.firebase_credentials.clone(),
            base: settings.fcm_base_url.trim_end_matches('/').to_owned(),
            account: OnceCell::new(),
            token: Mutex::new(None),
        }
    }

    /// The account, read once (Django's `_get_app`).
    async fn account(&self) -> Result<Arc<Account>, FcmError> {
        let load = || async {
            let source = self.source.as_ref().map(|s| s.expose().trim()).filter(|s| !s.is_empty());
            let source = source.ok_or(FcmError::Credentials("not configured"))?;
            let text = if source.starts_with('{') {
                source.to_owned()
            } else {
                tokio::fs::read_to_string(source)
                    .await
                    .map_err(|_| FcmError::Credentials("neither JSON nor a readable file"))?
            };
            parse_account(&text).map(Arc::new)
        };
        self.account.get_or_try_init(load).await.cloned()
    }

    /// A current access token, fetched when the kept one is near expiry.
    async fn access_token(&self, acct: &Account) -> Result<String, FcmError> {
        let mut kept = self.token.lock().await;
        if let Some((token, until)) = kept.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let jwt = assertion(&acct.email, &acct.token_uri, chrono::Utc::now().timestamp(), &acct.key)?;
        let form = form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer")
            .append_pair("assertion", &jwt)
            .finish();
        let req =
            self.http.post(&acct.token_uri).header(http::header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        let res = req.body(form).send().await.map_err(|e| FcmError::Token(e.to_string()))?;
        let status = res.status();
        let body: Value = res.json().await.unwrap_or_default();
        let Some(token) = body["access_token"].as_str().filter(|_| status.is_success()) else {
            return Err(FcmError::Token(format!("status {status}")));
        };
        let life = body["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60);
        *kept = Some((token.to_owned(), Instant::now() + Duration::from_secs(life)));
        Ok(token.to_owned())
    }

    /// Sends one notification to each of `tokens`; one result per token, in
    /// order. Per-token failures are results; the error is a whole call that
    /// failed (credentials, the token request).
    ///
    /// # Errors
    /// [`FcmError`] as above.
    pub async fn send_multicast(
        &self,
        tokens: &[String],
        title: &str,
        body: &str,
        data: &Map<String, Value>,
    ) -> Result<Vec<TokenResult>, FcmError> {
        if tokens.is_empty() {
            return Ok(Vec::new());
        }
        if tokens.len() > MAX_TOKENS_PER_CALL {
            return Err(FcmError::TooMany);
        }
        let acct = self.account().await?;
        let bearer = self.access_token(&acct).await?;
        let url = format!("{}/v1/projects/{}/messages:send", self.base, acct.project_id);
        let sends = tokens.iter().map(|token| {
            let req = self.http.post(&url).bearer_auth(&bearer).json(&message(token, title, body, data));
            async move {
                let (ok, error_code) = match req.send().await {
                    Ok(res) if res.status().is_success() => (true, None),
                    Ok(res) => {
                        let status = res.status().as_u16();
                        (false, Some(error_code(status, &res.json().await.unwrap_or_default())))
                    }
                    Err(e) => (false, Some(transport_code(&e).to_owned())),
                };
                TokenResult { token: token.clone(), ok, error_code }
            }
        });
        Ok(futures_util::future::join_all(sends).await)
    }
}

#[cfg(test)]
#[path = "fcm_tests.rs"]
mod tests;
