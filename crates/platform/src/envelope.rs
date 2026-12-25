//! The μLearn JSON envelope and the error type every handler returns.
//!
//! Every response the dashboard and the mobile app read has this shape:
//!
//! ```json
//! {"hasError": false, "statusCode": 200, "message": {"general": []}, "response": {}}
//! ```
//!
//! Token failures are the one exception: they answer HTTP 403 with
//! `statusCode: 1000` and no `response` key, which tells the clients to refresh
//! their access token. [`ApiError`] keeps both shapes byte-compatible with the
//! Django API so clients do not change during the route-by-route cutover.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde::Serialize;
use serde_json::{Map, Value, json};

/// Message shown for every unexpected server error (same text as Django).
pub const INTERNAL_MESSAGE: &str = "Something went wrong. Please try again.";

/// `{"general": [...], ...extra}`: the envelope's `message` object.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Message {
    /// Human-readable messages shown by the clients; Django also puts a
    /// serializer's error object here (`general_message=serializer.errors`).
    pub general: Vec<Value>,
    /// Extra keys merged after `general` (DRF field errors, for example).
    pub extra: Map<String, Value>,
}

impl Message {
    /// A message with one general line.
    pub fn general(text: impl Into<String>) -> Self {
        Self { general: vec![Value::String(text.into())], extra: Map::new() }
    }

    fn to_value(&self) -> Value {
        let mut map = Map::with_capacity(1 + self.extra.len());
        map.insert("general".into(), json!(self.general));
        for (k, v) in &self.extra {
            map.insert(k.clone(), v.clone());
        }
        Value::Object(map)
    }
}

#[derive(Serialize)]
struct Body<'a, T: Serialize> {
    #[serde(rename = "hasError")]
    has_error: bool,
    #[serde(rename = "statusCode")]
    status_code: u16,
    message: &'a Value,
    response: &'a T,
}

/// Serializes a full success envelope once, so hot read paths can cache the bytes.
///
/// ```
/// let bytes = platform::envelope::success_bytes(&serde_json::json!([1, 2])).unwrap();
/// assert_eq!(&bytes[..], br#"{"hasError":false,"statusCode":200,"message":{"general":[]},"response":[1,2]}"#);
/// ```
pub fn success_bytes<T: Serialize>(response: &T) -> serde_json::Result<Bytes> {
    success_bytes_with(&Message::default(), response)
}

/// Like [`success_bytes`] with general messages.
pub fn success_bytes_with<T: Serialize>(message: &Message, response: &T) -> serde_json::Result<Bytes> {
    let message = message.to_value();
    let body = Body { has_error: false, status_code: 200, message: &message, response };
    serde_json::to_vec(&body).map(Bytes::from)
}

/// A 200 response from pre-serialized envelope bytes.
pub fn json_bytes(status: StatusCode, bytes: Bytes) -> Response {
    let mut res = (status, bytes).into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    res
}

/// `200 {"hasError":false, ..., "response": <response>}`.
pub fn ok<T: Serialize>(response: &T) -> Response {
    match success_bytes(response) {
        Ok(bytes) => json_bytes(StatusCode::OK, bytes),
        Err(err) => ApiError::internal(err).into_response(),
    }
}

/// `200` with general messages and an empty `response` object.
pub fn ok_message(text: impl Into<String>) -> Response {
    match success_bytes_with(&Message::general(text), &json!({})) {
        Ok(bytes) => json_bytes(StatusCode::OK, bytes),
        Err(err) => ApiError::internal(err).into_response(),
    }
}

/// `200` with general messages and a response body.
pub fn ok_with<T: Serialize>(message: &Message, response: &T) -> Response {
    match success_bytes_with(message, response) {
        Ok(bytes) => json_bytes(StatusCode::OK, bytes),
        Err(err) => ApiError::internal(err).into_response(),
    }
}

/// Every way a request can fail, each mapped to the exact Django envelope.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// `400 {"hasError":true,"statusCode":400,"message":..., "response":...}`.
    #[error("bad request: {message:?}")]
    BadRequest {
        /// Envelope message.
        message: Box<Message>,
        /// Envelope response (`{}` unless the view sent data, e.g. DRF errors).
        response: Box<Value>,
    },
    /// `403` with `statusCode: 403`: known caller, not allowed.
    #[error("forbidden: {0}")]
    Forbidden(String),
    /// `403` with `statusCode: 1000`: refresh the token and retry.
    #[error("token rejected: {0}")]
    Token(&'static str),
    /// `404` for a route or resource the Rust API does not serve.
    #[error("not found")]
    NotFound,
    /// `404` with `statusCode: 404` and a view's own text
    /// (`get_failure_response(status_code=404, http_status_code=404)`).
    #[error("not found: {0}")]
    NotFoundText(String),
    /// `404` with a view's own text (`get_failure_response(http_status_code=404)`):
    /// the body's `statusCode` keeps that call's default, 400.
    #[error("missing: {0}")]
    Missing(String),
    /// `409` with `statusCode: 409` and a full message (a general line and
    /// extra keys such as `error_code`): the row changed since the caller
    /// read it.
    #[error("conflict: {0:?}")]
    Conflict(Box<Message>),
    /// `405` for a method the route does not serve, with DRF's text
    /// (`Method "PUT" not allowed.`).
    #[error("method not allowed: {0}")]
    MethodNotAllowed(String),
    /// `415` for a body DRF has no parser for.
    #[error("unsupported media type: {0}")]
    Unsupported(String),
    /// `429` with DRF's throttle text and a `Retry-After` header: the caller
    /// may try again after this many seconds.
    #[error("throttled for {0} s")]
    Throttled(u64),
    /// `429` with a route's own text and a `Retry-After` header.
    #[error("rate limited for {wait} s: {text}")]
    Limited {
        /// The general message.
        text: String,
        /// Seconds until the next request passes.
        wait: u64,
    },
    /// `503` with `statusCode: 503` and a route's own text: a service the
    /// route depends on (Discord, the mail queue) could not take the work.
    #[error("unavailable: {0}")]
    Unavailable(String),
    /// A failure with its own HTTP status, the body's `statusCode` the same,
    /// a full message (a general line and keys such as `error_code`) and a
    /// `response` payload (`get_failure_response(status_code=s,
    /// http_status_code=s)`). A status outside 400–599 is answered as 400.
    #[error("failed with {status}: {message:?}")]
    Failure {
        /// The HTTP status and `statusCode`.
        status: u16,
        /// Envelope message.
        message: Box<Message>,
        /// Envelope response.
        response: Box<Value>,
    },
    /// `500` with a random `error_id` that is also logged.
    #[error("internal error: {0}")]
    Internal(#[source] anyhow::Error),
    /// HTTP `400` whose body `statusCode` is `code`: a view's
    /// `get_failure_response(status_code=code)`, which keeps the HTTP status
    /// at its default, 400.
    #[error("failed with code {code}: {message:?}")]
    Coded {
        /// The body's `statusCode`.
        code: u16,
        /// Envelope message.
        message: Box<Message>,
    },
}

impl ApiError {
    /// `400` with one general message and `response: {}`.
    pub fn bad(text: impl Into<String>) -> Self {
        Self::BadRequest { message: Box::new(Message::general(text)), response: Box::new(json!({})) }
    }

    /// `400` with no general message and a `response` payload (DRF style
    /// `CustomResponse(response=...).get_failure_response()`).
    pub fn bad_response(response: Value) -> Self {
        Self::BadRequest { message: Box::default(), response: Box::new(response) }
    }

    /// `400` with field errors merged into `message` (`CustomResponse(message=errors)`).
    pub fn bad_fields(fields: Map<String, Value>) -> Self {
        Self::BadRequest {
            message: Box::new(Message { general: Vec::new(), extra: fields }),
            response: Box::new(json!({})),
        }
    }

    /// `400` whose one general message is a DRF error object
    /// (`CustomResponse(general_message=serializer.errors)`).
    ///
    /// ```
    /// use platform::envelope::ApiError;
    /// use serde_json::json;
    /// let err = ApiError::bad_general(json!({"label": ["This field is required."]}));
    /// let ApiError::BadRequest { message, .. } = err else { unreachable!() };
    /// assert_eq!(message.general, [json!({"label": ["This field is required."]})]);
    /// ```
    pub fn bad_general(errors: Value) -> Self {
        Self::BadRequest {
            message: Box::new(Message { general: vec![errors], extra: Map::new() }),
            response: Box::new(json!({})),
        }
    }

    /// HTTP `400` with `statusCode: code` and one general message.
    ///
    /// ```
    /// use platform::envelope::ApiError;
    /// let ApiError::Coded { code, message } = ApiError::coded(403, "No.") else { unreachable!() };
    /// assert_eq!((code, message.general[0].as_str()), (403, Some("No.")));
    /// ```
    pub fn coded(code: u16, text: impl Into<String>) -> Self {
        Self::Coded { code, message: Box::new(Message::general(text)) }
    }

    /// Wraps any error as a 500.
    pub fn internal(err: impl Into<anyhow::Error>) -> Self {
        Self::Internal(err.into())
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        Self::internal(err)
    }
}

fn failure(status: StatusCode, code: u16, message: &Message, response: &Value) -> Response {
    let message = message.to_value();
    let body = json!({"hasError": true, "statusCode": code, "message": message, "response": response});
    (status, axum::Json(body)).into_response()
}

fn too_many(text: String, wait: u64) -> Response {
    let mut res = failure(StatusCode::TOO_MANY_REQUESTS, 429, &Message::general(text), &json!({}));
    res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(wait));
    res
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::BadRequest { message, response } => failure(StatusCode::BAD_REQUEST, 400, &message, &response),
            Self::Forbidden(text) => failure(StatusCode::FORBIDDEN, 403, &Message::general(text), &json!({})),
            Self::Token(text) => {
                let body = json!({"hasError": true, "message": {"general": [text]}, "statusCode": 1000});
                (StatusCode::FORBIDDEN, axum::Json(body)).into_response()
            }
            Self::Failure { status, message, response } => {
                let http = StatusCode::from_u16(status)
                    .ok()
                    .filter(|s| s.is_client_error() || s.is_server_error())
                    .unwrap_or(StatusCode::BAD_REQUEST);
                failure(http, http.as_u16(), &message, &response)
            }
            Self::NotFound => failure(StatusCode::NOT_FOUND, 404, &Message::general("Not found"), &json!({})),
            Self::NotFoundText(text) => failure(StatusCode::NOT_FOUND, 404, &Message::general(text), &json!({})),
            Self::Missing(text) => failure(StatusCode::NOT_FOUND, 400, &Message::general(text), &json!({})),
            Self::Coded { code, message } => failure(StatusCode::BAD_REQUEST, code, &message, &json!({})),
            Self::Conflict(message) => failure(StatusCode::CONFLICT, 409, &message, &json!({})),
            Self::MethodNotAllowed(method) => failure(
                StatusCode::METHOD_NOT_ALLOWED,
                405,
                &Message::general(format!("Method \"{method}\" not allowed.")),
                &json!({}),
            ),
            Self::Unsupported(text) => {
                failure(StatusCode::UNSUPPORTED_MEDIA_TYPE, 415, &Message::general(text), &json!({}))
            }
            Self::Throttled(wait) => too_many(throttled_text(wait), wait),
            Self::Limited { text, wait } => too_many(text, wait),
            Self::Unavailable(text) => {
                failure(StatusCode::SERVICE_UNAVAILABLE, 503, &Message::general(text), &json!({}))
            }
            Self::Internal(err) => {
                let error_id = uuid::Uuid::new_v4().simple().to_string();
                tracing::error!(error_id = %error_id, error = ?err, "unhandled error");
                metrics::counter!("mulearn_internal_errors_total").increment(1);
                failure(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    500,
                    &Message::general(INTERNAL_MESSAGE),
                    &json!({"error_id": error_id}),
                )
            }
        }
    }
}

/// DRF's `Throttled` text for a wait of `wait` whole seconds.
///
/// ```
/// use platform::envelope::throttled_text;
/// assert_eq!(throttled_text(1), "Request was throttled. Expected available in 1 second.");
/// assert_eq!(throttled_text(42), "Request was throttled. Expected available in 42 seconds.");
/// ```
pub fn throttled_text(wait: u64) -> String {
    let unit = if wait == 1 { "second" } else { "seconds" };
    format!("Request was throttled. Expected available in {wait} {unit}.")
}

/// Result alias used by every handler.
pub type ApiResult<T = Response> = Result<T, ApiError>;

#[cfg(test)]
mod tests;
