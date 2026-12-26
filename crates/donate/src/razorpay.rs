//! Razorpay's REST API through `core.http` (W5-DON-4: 5 s to connect, 30 s
//! in all), at the configured origin with HTTP basic auth, and its payment
//! signatures checked in constant time.
//!
//! Errors map as Razorpay's Python client mapped them: a refusal whose
//! `error.code` is `BAD_REQUEST_ERROR` carries Razorpay's description,
//! anything else (another code, a network failure, a timeout, no keys) is
//! [`RzError::Failed`], logged here and answered with a fixed text
//! (W5-DON-13).

use std::fmt::Write as _;

use hmac::{Hmac, Mac};
use platform::Core;
use platform::config::Secret;
use serde_json::Value;
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// A failed call.
#[derive(Debug, PartialEq, Eq)]
pub enum RzError {
    /// Razorpay refused the request: its description.
    Refused(String),
    /// Anything else (already logged).
    Failed,
}

/// The client over the core's settings.
#[derive(Clone, Copy)]
pub struct Razorpay<'a> {
    http: &'a reqwest::Client,
    base: &'a str,
    key: &'a (String, Secret),
}

impl<'a> Razorpay<'a> {
    /// The client, or [`RzError::Failed`] (logged) when the keys are unset.
    ///
    /// # Errors
    /// No `RAZORPAY_ID` and `RAZORPAY_SECRET`.
    pub fn of(core: &'a Core) -> Result<Self, RzError> {
        let Some(key) = core.settings.razorpay.as_ref() else {
            tracing::error!("donate: RAZORPAY_ID and RAZORPAY_SECRET are not set");
            return Err(RzError::Failed);
        };
        Ok(Self { http: &core.http, base: core.settings.razorpay_base_url.trim_end_matches('/'), key })
    }

    /// The secret the signatures are made with.
    pub fn secret(&self) -> &Secret {
        &self.key.1
    }

    /// `POST /v1/<path>` with a JSON body.
    ///
    /// # Errors
    /// See [`RzError`].
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, RzError> {
        self.send(self.http.post(self.url(path)).json(body), path).await
    }

    /// `GET /v1/<path>`.
    ///
    /// # Errors
    /// See [`RzError`].
    pub async fn get(&self, path: &str) -> Result<Value, RzError> {
        self.send(self.http.get(self.url(path)), path).await
    }

    fn url(&self, path: &str) -> String {
        format!("{}/v1/{path}", self.base)
    }

    async fn send(&self, req: reqwest::RequestBuilder, path: &str) -> Result<Value, RzError> {
        let res = req.basic_auth(&self.key.0, Some(self.key.1.expose())).send().await.map_err(|e| {
            tracing::error!(path, error = %e, "donate: Razorpay unreachable");
            RzError::Failed
        })?;
        let status = res.status();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(body);
        }
        let error = &body["error"];
        if error["code"] == "BAD_REQUEST_ERROR" {
            let text = error["description"].as_str().unwrap_or_default().to_owned();
            tracing::warn!(path, %status, "donate: Razorpay refused the request");
            return Err(RzError::Refused(text));
        }
        tracing::error!(path, %status, code = %error["code"], "donate: Razorpay failed");
        Err(RzError::Failed)
    }
}

/// `hex(HMAC-SHA256(secret, message))`, the signature Razorpay Checkout
/// hands the browser.
///
/// ```
/// let s = donate::razorpay::signature("secret", "order_1|pay_1");
/// assert_eq!(s.len(), 64);
/// assert_eq!(s, donate::razorpay::signature("secret", "order_1|pay_1"));
/// assert_ne!(s, donate::razorpay::signature("secret", "order_1|pay_2"));
/// ```
#[must_use]
pub fn signature(secret: &str, message: &str) -> String {
    // HMAC takes a key of any length.
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key");
    mac.update(message.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in mac.finalize().into_bytes() {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// Whether `given` is the signature of `message`, compared in constant time
/// (Django's `hmac.compare_digest`; a non-ASCII signature is a mismatch,
/// not an error).
///
/// ```
/// use platform::config::Secret;
/// use donate::razorpay::{signature, signed};
/// let key = Secret::new("k");
/// assert!(signed(&key, "a|b", &signature("k", "a|b")));
/// assert!(!signed(&key, "a|b", &signature("k", "a|c")));
/// assert!(!signed(&key, "a|b", "é"));
/// ```
#[must_use]
pub fn signed(secret: &Secret, message: &str, given: &str) -> bool {
    signature(secret.expose(), message).as_bytes().ct_eq(given.as_bytes()).into()
}

/// A Razorpay id as Django read it from the body: Python's `str()` of the
/// value, `"None"` when absent.
#[must_use]
pub fn id_text(v: Option<&Value>) -> String {
    v.map_or_else(|| "None".to_owned(), platform::py::to_str)
}

/// Whether `id` may go into a Razorpay path: 1 to 100 ASCII letters,
/// digits or underscores (`pay_…`, `order_…`, `sub_…`).
///
/// ```
/// use donate::razorpay::path_safe;
/// assert!(path_safe("pay_29QQoUBi66xm2f"));
/// assert!(!path_safe("") && !path_safe("../orders") && !path_safe("pay 1"));
/// assert!(!path_safe(&"a".repeat(101)));
/// ```
#[must_use]
pub fn path_safe(id: &str) -> bool {
    (1..=100).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_a_known_vector() {
        // RFC 4231 test case 2.
        assert_eq!(
            signature("Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn ids_read_as_python_printed_them() {
        assert_eq!(id_text(None), "None");
        assert_eq!(id_text(Some(&Value::Null)), "None");
        assert_eq!(id_text(Some(&serde_json::json!("pay_1"))), "pay_1");
        assert_eq!(id_text(Some(&serde_json::json!(12))), "12");
    }

    #[test]
    fn a_signature_of_another_length_never_matches() {
        let key = Secret::new("k");
        let good = signature("k", "m");
        assert!(!signed(&key, "m", &good[..63]));
        assert!(!signed(&key, "m", &format!("{good}0")));
        assert!(!signed(&key, "m", &good.to_uppercase()));
    }
}
