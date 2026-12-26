//! QSeverse (`integrations/qseverse/…`, Django `api/integrations/qseverse/`):
//! μLearn's verifiable credentials.
//!
//! Every call goes to `QSEVERSE_BASE_URL` joined to its path with exactly
//! one `/` (W5-QSV-6), with `Authorization: ApiKey <QSEVERSE_API_KEY>`. Any
//! failure (unset settings, a network error, a status outside 2xx, a body
//! that is not JSON) is logged and answered as Django answered it: 400 with
//! `response: {"error": "Partner service error. Please try again."}`.
//!
//! - [`issue`]: `issue-vc/`, built on the server (W5-QSV-1, -5).
//! - [`reads`]: the connected users, the DID search and the credential
//!   templates (W5-QSV-2, -3, -4).

pub mod issue;
pub mod reads;

use platform::{ApiError, Core};
use serde_json::{Value, json};

/// The text of every partner failure.
pub const PARTNER_ERROR: &str = "Partner service error. Please try again.";

/// A failed call (already logged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed;

impl From<Failed> for ApiError {
    fn from(_: Failed) -> Self {
        ApiError::bad_response(json!({"error": PARTNER_ERROR}))
    }
}

/// `base` and `path` joined with exactly one `/`.
///
/// ```
/// use integrations::qseverse::url;
/// assert_eq!(url("https://qs.example", "api/app/connected-users"), "https://qs.example/api/app/connected-users");
/// assert_eq!(url("https://qs.example/", "/api/x"), "https://qs.example/api/x");
/// assert_eq!(url("https://qs.example/v1//", "api/x"), "https://qs.example/v1/api/x");
/// ```
pub fn url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

/// The client over the core's settings.
#[derive(Clone, Copy)]
pub struct Qseverse<'a> {
    http: &'a reqwest::Client,
    base: &'a str,
    key: &'a str,
}

impl<'a> Qseverse<'a> {
    /// The client.
    ///
    /// # Errors
    /// [`Failed`] (logged) when `QSEVERSE_BASE_URL` or `QSEVERSE_API_KEY` is
    /// unset.
    pub fn of(core: &'a Core) -> Result<Self, Failed> {
        let s = &core.settings;
        if let (Some(base), Some(key)) = (s.qseverse_base_url.as_deref(), s.qseverse_api_key.as_ref()) {
            return Ok(Self { http: &core.http, base, key: key.expose() });
        }
        tracing::error!("qseverse: QSEVERSE_BASE_URL and QSEVERSE_API_KEY must both be set");
        Err(Failed)
    }

    /// The API key (Django also sends it in the issue body).
    pub fn key(&self) -> &str {
        self.key
    }

    /// `GET <path>?<query>`.
    ///
    /// # Errors
    /// [`Failed`].
    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, Failed> {
        let mut target = url(self.base, path);
        if !query.is_empty() {
            target.push('?');
            target.push_str(&form_urlencoded::Serializer::new(String::new()).extend_pairs(query).finish());
        }
        self.send(self.http.get(target), path).await
    }

    /// `POST <path>` with a JSON body.
    ///
    /// # Errors
    /// [`Failed`].
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, Failed> {
        self.send(self.http.post(url(self.base, path)).body(body.to_string()), path).await
    }

    async fn send(&self, req: reqwest::RequestBuilder, path: &str) -> Result<Value, Failed> {
        let fail = |what: &str, detail: String| {
            tracing::error!(path, detail, "qseverse: {what}");
            Failed
        };
        let res = req
            .header("content-type", "application/json")
            .header("authorization", format!("ApiKey {}", self.key))
            .send()
            .await
            .map_err(|e| fail("unreachable", e.to_string()))?;
        let status = res.status();
        if !status.is_success() {
            return Err(fail("refused", status.to_string()));
        }
        let bytes = res.bytes().await.map_err(|e| fail("cut answer", e.to_string()))?;
        serde_json::from_slice(&bytes).map_err(|e| fail("answer is not JSON", e.to_string()))
    }
}

/// QSeverse's answer as the envelope's `response`: `null` is `{}`, as
/// `CustomResponse(response=None)` sends it.
///
/// ```
/// use integrations::qseverse::as_response;
/// use serde_json::json;
/// assert_eq!(as_response(json!(null)), json!({}));
/// assert_eq!(as_response(json!([1])), json!([1]));
/// ```
pub fn as_response(answer: Value) -> Value {
    if answer.is_null() { json!({}) } else { answer }
}
