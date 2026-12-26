//! KKEM's API through `core.http`, at the DWMS row's `base_url` with its
//! bearer key and no `Content-Type`, as Django sent it. Bodies are built
//! from JSON values and written as Python's `json.dumps` wrote them
//! (W5-KKM-4).
//!
//! Answers are read defensively: a missing `request_status` or `data` is
//! [`NO_ANSWER`], never a 500 (W5-KKM-20).

use platform::ApiError;
use platform::envelope::Message;
use platform::py::{dumps, truthy};
use serde_json::{Map, Value, json};

use super::Dwms;

/// `update/muLearnId` could not be reached or did not answer JSON.
pub const UNREACHABLE: &str = "Could not reach KKEM. Please try again.";
/// KKEM's answer lacked what the call needs, or was not JSON.
pub const NO_ANSWER: &str = "Could not get a valid response from KKEM.";
/// `jobseeker-details` timed out.
pub const SLOW: &str = "KKEM did not respond in time. Please try again.";
/// KKEM refused the jobseeker id.
pub const BAD_JSID: &str = "Invalid jsid";
/// KKEM refused a read without saying why.
pub const UNKNOWN: &str = "Unknown Error";

/// The client over one request's DWMS row.
#[derive(Clone, Copy)]
pub struct Kkem<'a> {
    http: &'a reqwest::Client,
    base: &'a str,
    dwms: &'a Dwms,
}

impl<'a> Kkem<'a> {
    /// The client.
    ///
    /// # Errors
    /// A 500 logged as configuration when the row has no `base_url`.
    pub fn new(http: &'a reqwest::Client, dwms: &'a Dwms) -> Result<Self, ApiError> {
        Ok(Self { http, base: dwms.base_url()?, dwms })
    }

    /// `POST {base}/MuLearn/api/<path>` with `body`: the parsed JSON answer
    /// (any status), `Ok(None)` for a body that is not JSON.
    async fn post(&self, path: &str, body: &Value) -> Result<Option<Value>, reqwest::Error> {
        let res = self
            .http
            .post(format!("{}/MuLearn/api/{path}", self.base))
            .header("authorization", format!("Bearer {}", self.dwms.token.expose()))
            .body(dumps(body))
            .send()
            .await?;
        let bytes = res.bytes().await?;
        Ok(serde_json::from_slice(&bytes).ok())
    }

    /// Tells KKEM that `jsid` is the account `muid` with `email`
    /// (`send_data_to_kkem`).
    ///
    /// # Errors
    /// 400 [`UNREACHABLE`], [`NO_ANSWER`] or [`BAD_JSID`].
    pub async fn update_mu_id(&self, muid: &str, jsid: i64, email: &str) -> Result<(), ApiError> {
        let body = json!({"mu_id": muid, "jsid": jsid, "email_id": email});
        match self.post("update/muLearnId", &body).await {
            Ok(Some(answer)) => update_outcome(&answer).map_err(ApiError::bad),
            Ok(None) => Err(ApiError::bad(UNREACHABLE)),
            Err(e) => {
                tracing::warn!(error = %e, "kkem: update/muLearnId failed");
                Err(ApiError::bad(UNREACHABLE))
            }
        }
    }

    /// KKEM's profile of the jobseeker `jsid` (`jobseeker-details`).
    ///
    /// # Errors
    /// 400 with KKEM's `msg`, [`UNKNOWN`], [`SLOW`] or [`NO_ANSWER`].
    pub async fn jobseeker(&self, jsid: i64) -> Result<Value, ApiError> {
        match self.post("jobseeker-details", &json!({"job_seeker_id": jsid})).await {
            Ok(Some(answer)) => jobseeker_outcome(answer),
            Ok(None) => Err(ApiError::bad(NO_ANSWER)),
            Err(e) if e.is_timeout() => Err(ApiError::bad(SLOW)),
            Err(e) => {
                tracing::warn!(error = %e, "kkem: jobseeker-details failed");
                Err(ApiError::bad(NO_ANSWER))
            }
        }
    }
}

/// The outcome of an `update/muLearnId` answer.
///
/// ```
/// use integrations::kkem::client::{BAD_JSID, NO_ANSWER, update_outcome};
/// use serde_json::json;
/// assert_eq!(update_outcome(&json!({"request_status": true})), Ok(()));
/// assert_eq!(update_outcome(&json!({"request_status": 0})), Err(BAD_JSID));
/// assert_eq!(update_outcome(&json!({"status": true})), Err(NO_ANSWER));
/// assert_eq!(update_outcome(&json!([true])), Err(NO_ANSWER));
/// ```
///
/// # Errors
/// The general message.
pub fn update_outcome(answer: &Value) -> Result<(), &'static str> {
    match answer.get("request_status") {
        Some(status) if truthy(status) => Ok(()),
        Some(_) => Err(BAD_JSID),
        None => Err(NO_ANSWER),
    }
}

/// The outcome of a `jobseeker-details` answer: its `data` (unwrapped from
/// `response` when KKEM nests it), or KKEM's refusal.
///
/// ```
/// use integrations::kkem::client::jobseeker_outcome;
/// use serde_json::json;
/// let ok = json!({"response": {"request_status": true, "data": {"name": "A"}}});
/// assert_eq!(jobseeker_outcome(ok).unwrap(), json!({"name": "A"}));
/// assert_eq!(jobseeker_outcome(json!({"request_status": 1, "data": null})).unwrap(), json!({}));
/// assert!(jobseeker_outcome(json!({"request_status": false, "msg": "No such id"})).is_err());
/// assert!(jobseeker_outcome(json!({"request_status": true})).is_err());
/// ```
///
/// # Errors
/// 400 with KKEM's `msg` ([`UNKNOWN`] when absent) or [`NO_ANSWER`].
pub fn jobseeker_outcome(answer: Value) -> Result<Value, ApiError> {
    let mut answer = answer;
    if let Some(inner) = answer.as_object_mut().and_then(|m| m.remove("response")) {
        answer = inner;
    }
    let Value::Object(mut map) = answer else { return Err(ApiError::bad(NO_ANSWER)) };
    let Some(status) = map.get("request_status") else { return Err(ApiError::bad(NO_ANSWER)) };
    if !truthy(status) {
        let msg = map.remove("msg").unwrap_or_else(|| json!(UNKNOWN));
        return Err(general(msg));
    }
    match map.remove("data") {
        Some(Value::Null) => Ok(json!({})),
        Some(data) => Ok(data),
        None => Err(ApiError::bad(NO_ANSWER)),
    }
}

/// A 400 whose `general` is `value` as `CustomResponse(general_message=…)`
/// lays it out: a list as it is, null as none, anything else as one item.
fn general(value: Value) -> ApiError {
    let general = match value {
        Value::Array(items) => items,
        Value::Null => Vec::new(),
        other => vec![other],
    };
    ApiError::BadRequest { message: Box::new(Message { general, extra: Map::new() }), response: Box::new(json!({})) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn general_of(err: ApiError) -> Vec<Value> {
        let ApiError::BadRequest { message, .. } = err else { panic!("{err:?}") };
        message.general
    }

    #[test]
    fn a_refusal_carries_kkems_message_as_django_laid_it_out() {
        let refused =
            |msg: Value| general_of(jobseeker_outcome(json!({"request_status": false, "msg": msg})).unwrap_err());
        assert_eq!(refused(json!("No such id")), [json!("No such id")]);
        assert_eq!(refused(json!(["a", "b"])), [json!("a"), json!("b")]);
        assert_eq!(refused(Value::Null), Vec::<Value>::new());
        assert_eq!(general_of(jobseeker_outcome(json!({"request_status": ""})).unwrap_err()), [json!(UNKNOWN)]);
        assert_eq!(general_of(jobseeker_outcome(json!("x")).unwrap_err()), [json!(NO_ANSWER)]);
        assert_eq!(general_of(jobseeker_outcome(json!({"data": 1})).unwrap_err()), [json!(NO_ANSWER)]);
    }

    #[test]
    fn only_a_top_level_response_is_unwrapped() {
        let nested = json!({"request_status": true, "data": {"response": 1}});
        assert_eq!(jobseeker_outcome(nested).unwrap(), json!({"response": 1}));
        assert_eq!(jobseeker_outcome(json!({"response": {"request_status": 1, "data": [2]}})).unwrap(), json!([2]));
    }
}
