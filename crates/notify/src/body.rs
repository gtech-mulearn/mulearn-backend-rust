//! Request bodies.

use axum::http::HeaderMap;
use platform::envelope::ApiError;
use platform::form::Body;

/// A request body, or its shape error (a JSON list, a bad form) as a
/// serializer's `general` error.
///
/// # Errors
/// An unreadable body, or one that is not an object.
pub fn parse(headers: &HeaderMap, bytes: &[u8]) -> Result<Body, ApiError> {
    let body = Body::parse(headers, bytes)?;
    match body.shape_errors() {
        Some(errors) => Err(errors.into_general_error()),
        None => Ok(body),
    }
}
