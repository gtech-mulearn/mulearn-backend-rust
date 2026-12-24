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
    /// `500` with a random `error_id` that is also logged.
    #[error("internal error: {0}")]
    Internal(#[source] anyhow::Error),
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
            Self::NotFound => failure(StatusCode::NOT_FOUND, 404, &Message::general("Not found"), &json!({})),
            Self::NotFoundText(text) => failure(StatusCode::NOT_FOUND, 404, &Message::general(text), &json!({})),
            Self::Missing(text) => failure(StatusCode::NOT_FOUND, 400, &Message::general(text), &json!({})),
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
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    async fn body(res: Response) -> (StatusCode, Value) {
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn token_error_has_no_response_key() {
        let (status, v) = body(ApiError::Token("Empty Token").into_response()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(v, json!({"hasError": true, "message": {"general": ["Empty Token"]}, "statusCode": 1000}));
    }

    #[tokio::test]
    async fn bad_request_shapes() {
        let (status, v) = body(ApiError::bad("Invalid muid").into_response()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(v["message"]["general"], json!(["Invalid muid"]));
        assert_eq!(v["response"], json!({}));
        let mut fields = Map::new();
        fields.insert("is_public".into(), json!(["This field is required."]));
        let (_, v) = body(ApiError::bad_fields(fields).into_response()).await;
        assert_eq!(v["message"], json!({"general": [], "is_public": ["This field is required."]}));
    }

    #[tokio::test]
    async fn internal_error_hides_details() {
        let (status, v) = body(ApiError::internal(anyhow::anyhow!("secret")).into_response()).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(v["message"]["general"], json!([INTERNAL_MESSAGE]));
        assert_eq!(v["response"]["error_id"].as_str().unwrap().len(), 32);
        assert!(!v.to_string().contains("secret"));
    }

    #[tokio::test]
    async fn unavailable_is_a_503_with_its_text() {
        let (status, v) = body(ApiError::Unavailable("Try later.".into()).into_response()).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            v,
            json!({"hasError": true, "statusCode": 503, "message": {"general": ["Try later."]}, "response": {}})
        );
    }

    #[tokio::test]
    async fn conflict_keeps_the_general_line_and_its_code() {
        let mut extra = serde_json::Map::new();
        extra.insert("error_code".into(), json!("TASK_MODIFIED"));
        let message = Message { general: vec![json!("Task was modified.")], extra };
        let (status, v) = body(ApiError::Conflict(Box::new(message)).into_response()).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(v["statusCode"], 409);
        assert_eq!(v["message"], json!({"general": ["Task was modified."], "error_code": "TASK_MODIFIED"}));
        assert_eq!(v["hasError"], true);
    }

    #[tokio::test]
    async fn forbidden_not_found_and_unsupported_shapes() {
        let (status, v) = body(ApiError::Forbidden("You do not have the required role".into()).into_response()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(v["statusCode"], 403, "a 403 that is not a token refusal must not trigger a client refresh");
        let (status, v) = body(ApiError::NotFound.into_response()).await;
        assert_eq!((status, v["statusCode"].clone()), (StatusCode::NOT_FOUND, json!(404)));
        let (status, v) =
            body(ApiError::Unsupported("Unsupported media type \"text/plain\" in request.".into()).into_response())
                .await;
        assert_eq!((status, v["statusCode"].clone()), (StatusCode::UNSUPPORTED_MEDIA_TYPE, json!(415)));
        let (status, _) = body(ApiError::from(sqlx::Error::RowNotFound).into_response()).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let (status, v) = body(ok_message("Saved")).await;
        assert_eq!(
            (status, v["message"]["general"].clone(), v["response"].clone()),
            (StatusCode::OK, json!(["Saved"]), json!({}))
        );
    }

    #[tokio::test]
    async fn method_not_allowed_and_throttled_shapes() {
        let (status, v) = body(ApiError::MethodNotAllowed("PUT".into()).into_response()).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(
            v,
            json!({"hasError": true, "statusCode": 405, "message": {"general": ["Method \"PUT\" not allowed."]}, "response": {}})
        );
        let res = ApiError::Throttled(7).into_response();
        assert_eq!(res.headers()[header::RETRY_AFTER], "7");
        let (status, v) = body(res).await;
        assert_eq!((status, v["statusCode"].clone()), (StatusCode::TOO_MANY_REQUESTS, json!(429)));
        assert_eq!(v["message"]["general"], json!(["Request was throttled. Expected available in 7 seconds."]));
    }

    #[test]
    fn success_key_order_matches_django() {
        let bytes = success_bytes_with(&Message::general("hi"), &json!({"a": 1})).unwrap();
        assert_eq!(
            std::str::from_utf8(&bytes).unwrap(),
            r#"{"hasError":false,"statusCode":200,"message":{"general":["hi"]},"response":{"a":1}}"#
        );
    }
}
