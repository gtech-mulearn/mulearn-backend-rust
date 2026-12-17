//! Request ids: every request and every response carries `x-request-id`.
//!
//! nginx sets the header from `$request_id` (32 hex characters), so one id
//! follows a request through nginx, mulearn-api, the authserver and the logs.
//! Rust keeps an incoming id only if it is 1 to 64 characters from
//! `A-Z a-z 0-9 - _ . :`, and otherwise replaces it with a new UUID. The id
//! is written to logs and sent to other services, so a client must not be
//! able to put arbitrary text or megabytes there.
//!
//! The id is also stored in the request's extensions as [`RequestId`]:
//! handlers that call another service take it as an extractor and forward it.

use std::convert::Infallible;

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;

/// The header name, `x-request-id`.
pub const HEADER: HeaderName = HeaderName::from_static("x-request-id");

const MAX_LEN: usize = 64;

/// The id of the current request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestId(HeaderValue);

impl RequestId {
    /// A new random id (a UUID v4).
    pub fn generate() -> Self {
        let mut buf = uuid::Uuid::encode_buffer();
        let text = uuid::Uuid::new_v4().hyphenated().encode_lower(&mut buf);
        Self(HeaderValue::from_str(text).unwrap_or_else(|_| HeaderValue::from_static("-")))
    }

    /// The id as a header value, to forward to another service.
    pub fn header_value(&self) -> &HeaderValue {
        &self.0
    }

    /// The id as text.
    pub fn as_str(&self) -> &str {
        self.0.to_str().unwrap_or("-")
    }
}

/// Whether an incoming id can be kept as is.
///
/// ```
/// use platform::request_id::is_acceptable;
/// assert!(is_acceptable("4f6c2b0e9a1d4c7b8e2f3a5d6c7b8e9f"));
/// assert!(is_acceptable("from-nginx-1"));
/// assert!(!is_acceptable(""));
/// assert!(!is_acceptable("has space"));
/// assert!(!is_acceptable(&"a".repeat(65)));
/// ```
pub fn is_acceptable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_LEN
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

/// Keeps or replaces the incoming id, stores it in the request and copies it
/// to the response.
pub async fn middleware(mut req: Request, next: Next) -> Response {
    let id = req
        .headers()
        .get(&HEADER)
        .filter(|v| v.to_str().is_ok_and(is_acceptable))
        .cloned()
        .map_or_else(RequestId::generate, RequestId);
    req.headers_mut().insert(HEADER, id.0.clone());
    req.extensions_mut().insert(id.clone());
    let mut res = next.run(req).await;
    res.headers_mut().insert(HEADER, id.0);
    res
}

impl<S: Send + Sync> FromRequestParts<S> for RequestId {
    type Rejection = Infallible;

    /// The id set by [`middleware`]; a new one when the middleware is not
    /// installed (some unit tests).
    fn from_request_parts(parts: &mut Parts, _state: &S) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Ok(parts.extensions.get::<Self>().cloned().unwrap_or_else(Self::generate)))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn generated_ids_are_acceptable_uuids() {
        let id = RequestId::generate();
        assert_eq!(id.as_str().len(), 36);
        assert!(is_acceptable(id.as_str()));
        assert_ne!(id, RequestId::generate());
    }

    proptest! {
        /// Whatever a client sends, a kept id is short and safe to log or forward.
        #[test]
        fn kept_ids_are_short_and_plain(s in ".{0,80}") {
            if is_acceptable(&s) {
                prop_assert!(!s.is_empty() && s.len() <= MAX_LEN);
                prop_assert!(s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c)));
                prop_assert!(HeaderValue::from_str(&s).is_ok());
            }
        }
    }
}
