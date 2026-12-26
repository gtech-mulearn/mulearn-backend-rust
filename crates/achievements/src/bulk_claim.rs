//! `POST dashboard/achievement/bulk-claim/`: Django's
//! `BulkClaimTaskAchievementAPIView`. A service holding the backend key
//! (`Api-Key` header, `BACKEND_API_KEY`) queues the Celery job that checks
//! and issues every achievement for the users active in a date range
//! (`bulk_check_and_issue_achievements`, run by Django's workers until its
//! route moves to the Rust worker, which runs it with [`crate::sync`]).
//!
//! `date_from` and `date_to` default to yesterday (UTC, as Django's server
//! clock). Each is read as Python's `datetime.fromisoformat`; the job gets
//! the date part (W2-IGA-69). The body is JSON or a URL-encoded form; any
//! other type, multipart included, is 415 (W2-IGA-71).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::WWW_AUTHENTICATE;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::NaiveDate;
use platform::auth::MaybeUser;
use platform::celery::Task;
use platform::config::Secret;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use serde_json::{Map, Value, json};

use crate::AchievementsState;

/// The Celery task Django's `.delay()` names.
pub const TASK: &str = "mu_celery.achievement_tasks.bulk_check_and_issue_achievements";
/// The header the key comes in (Django's `BackendApiKeyPermission`).
pub const KEY_HEADER: &str = "Api-Key";
/// Queued.
pub const SCHEDULED: &str = "Bulk sync job scheduled successfully.";
/// `date_from` after `date_to`.
pub const BAD_RANGE: &str = "Invalid date range: date_from cannot be after date_to.";
/// A range longer than [`MAX_DAYS`], which the Rust job refuses (W5-CEL-3).
pub const TOO_LONG: &str = "Invalid date range: at most 31 days at a time.";
/// The longest range one job checks, both ends counted.
pub const MAX_DAYS: i64 = 31;
/// A date Python cannot read.
pub const BAD_DATE: &str = "Invalid date format. Use ISO format (YYYY-MM-DD).";
/// Anything else (a body that is not an object, a date that is not text, the
/// broker down): Django's `except Exception`.
pub const UNEXPECTED: &str = "An unexpected error occurred.";
/// DRF's `PermissionDenied`, for a logged-in caller without the key.
pub const DENIED: &str = "You do not have permission to perform this action.";
/// DRF's `NotAuthenticated`, for an anonymous caller without the key.
pub const NO_LOGIN: &str = "Authentication credentials were not provided.";

/// Whether the request carries the backend key. No key configured refuses
/// every caller.
///
/// ```
/// use achievements::bulk_claim::key_matches;
/// use axum::http::HeaderMap;
/// use platform::config::Secret;
/// let mut h = HeaderMap::new();
/// let key = Secret::new("k-1");
/// assert!(!key_matches(&h, Some(&key)));
/// h.insert("Api-Key", "k-1".parse().unwrap());
/// assert!(key_matches(&h, Some(&key)));
/// assert!(!key_matches(&h, None));
/// ```
pub fn key_matches(headers: &HeaderMap, key: Option<&Secret>) -> bool {
    let sent = headers.get(KEY_HEADER).and_then(|v| v.to_str().ok());
    matches!((key, sent), (Some(key), Some(sent)) if key.matches(sent))
}

/// DRF's answer to a caller without the key: 401 with a `WWW-Authenticate`
/// challenge when nobody is logged in (Django's default authentication names
/// one), 403 otherwise.
fn refused(logged_in: bool) -> Response {
    if logged_in {
        return ApiError::Forbidden(DENIED.to_owned()).into_response();
    }
    let body = json!({"hasError": true, "statusCode": 401, "message": {"general": [NO_LOGIN]}, "response": {}});
    let mut res = envelope::json_bytes(StatusCode::UNAUTHORIZED, Bytes::from(body.to_string()));
    res.headers_mut().insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"api\""));
    res
}

/// Why a range was not read.
#[derive(Debug, PartialEq, Eq)]
pub enum RangeError {
    /// A value Python's `fromisoformat` rejects, or `date_from > date_to`.
    Refused(&'static str),
    /// A value that is not text (Python's `TypeError`).
    Unexpected,
}

/// One date field: absent is `default`; text is read as Python 3.10's
/// `datetime.fromisoformat` and keeps its wall date.
///
/// ```
/// use achievements::bulk_claim::{RangeError, field};
/// use serde_json::json;
/// let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
/// assert_eq!(field(None, d), Ok(d));
/// assert_eq!(field(Some(&json!("2026-12-01T23:30:00+05:30")), d).unwrap().to_string(), "2026-12-01");
/// assert!(matches!(field(Some(&json!("2026-12-1")), d), Err(RangeError::Refused(_))));
/// assert_eq!(field(Some(&json!(20261201)), d), Err(RangeError::Unexpected));
/// ```
///
/// # Errors
/// [`RangeError::Refused`] for unreadable text, [`RangeError::Unexpected`]
/// for a value that is not text.
pub fn field(value: Option<&Value>, default: NaiveDate) -> Result<NaiveDate, RangeError> {
    match value {
        None => Ok(default),
        Some(Value::String(text)) => {
            platform::dateparse::fromisoformat(text).map(|(t, _)| t.date()).ok_or(RangeError::Refused(BAD_DATE))
        }
        Some(_) => Err(RangeError::Unexpected),
    }
}

/// The body as the view reads it: JSON or a URL-encoded form, as DRF's
/// parsers read them. A body of any other type, multipart included, is 415
/// with DRF's text (W2-IGA-71: no caller sends one; Django read multipart
/// and answered [`UNEXPECTED`] to the rest). A body that does not parse,
/// or JSON that is not an object, is [`UNEXPECTED`], as Django.
///
/// ```
/// use achievements::bulk_claim::read_body;
/// use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
/// use axum::response::IntoResponse;
/// let with = |ct: &'static str| HeaderMap::from_iter([(header::CONTENT_TYPE, HeaderValue::from_static(ct))]);
/// let body = read_body(&with("application/json"), br#"{"date_from": "2026-12-01"}"#).unwrap();
/// assert_eq!(body.get("date_from"), Some(&serde_json::json!("2026-12-01")));
/// let refused = read_body(&with("multipart/form-data; boundary=x"), b"--x--\r\n").unwrap_err();
/// assert_eq!(refused.into_response().status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
/// assert_eq!(read_body(&with("application/json"), b"[1]").unwrap_err().into_response().status(), 400);
/// ```
///
/// # Errors
/// As above.
pub fn read_body(headers: &HeaderMap, bytes: &[u8]) -> Result<Body, ApiError> {
    match Body::parse(headers, bytes) {
        Ok(body) if body.non_object.is_none() => Ok(body),
        Err(e @ ApiError::Unsupported(_)) => Err(e),
        _ => Err(ApiError::bad(UNEXPECTED)),
    }
}

/// The range in `body`, defaulting both ends to `yesterday`.
///
/// # Errors
/// As [`field`]; [`BAD_RANGE`] when `date_from` is after `date_to`.
pub fn range(body: &Body, yesterday: NaiveDate) -> Result<(NaiveDate, NaiveDate), RangeError> {
    let from = field(body.get("date_from"), yesterday)?;
    let to = field(body.get("date_to"), yesterday)?;
    if from > to {
        return Err(RangeError::Refused(BAD_RANGE));
    }
    Ok((from, to))
}

/// Refuses a range the Rust job does not take: `from` after `to`, or more
/// than [`MAX_DAYS`] days (W5-CEL-3).
///
/// ```
/// use achievements::bulk_claim::{BAD_RANGE, TOO_LONG, span};
/// let d = |m, n| chrono::NaiveDate::from_ymd_opt(2026, m, n).unwrap();
/// assert_eq!((span(d(1, 1), d(1, 31)), span(d(1, 5), d(1, 5))), (Ok(()), Ok(())));
/// assert_eq!(span(d(1, 1), d(2, 1)), Err(TOO_LONG));
/// assert_eq!(span(d(1, 2), d(1, 1)), Err(BAD_RANGE));
/// ```
///
/// # Errors
/// [`BAD_RANGE`] or [`TOO_LONG`].
pub fn span(from: NaiveDate, to: NaiveDate) -> Result<(), &'static str> {
    if from > to {
        return Err(BAD_RANGE);
    }
    if (to - from).num_days() >= MAX_DAYS {
        return Err(TOO_LONG);
    }
    Ok(())
}

/// The job for `from..=to`, with Django's keyword arguments.
///
/// ```
/// let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 24).unwrap();
/// let t = achievements::bulk_claim::task(d, d);
/// assert!(t.args.is_empty());
/// assert_eq!(serde_json::Value::Object(t.kwargs).to_string(),
///     r#"{"date_from_str":"2026-12-24","date_to_str":"2026-12-24","performed_by_id":null}"#);
/// ```
#[must_use]
pub fn task(from: NaiveDate, to: NaiveDate) -> Task {
    let mut kwargs = Map::new();
    kwargs.insert("date_from_str".into(), json!(from.to_string()));
    kwargs.insert("date_to_str".into(), json!(to.to_string()));
    kwargs.insert("performed_by_id".into(), Value::Null);
    Task { kwargs, ..Task::new(TASK, Vec::new()) }
}

/// `POST bulk-claim/`.
///
/// # Errors
/// 400 with Django's texts; 415 as [`read_body`]; refusals as [`refused`].
pub async fn bulk_claim(
    State(st): State<AchievementsState>,
    MaybeUser(user): MaybeUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    if !key_matches(&headers, st.core.settings.backend_api_key.as_ref()) {
        return Ok(refused(user.is_some()));
    }
    let body = read_body(&headers, &bytes)?;
    let yesterday = chrono::Utc::now().date_naive() - chrono::Duration::days(1);
    let (from, to) = match range(&body, yesterday) {
        Ok(range) => range,
        Err(RangeError::Refused(text)) => return Err(ApiError::bad(text)),
        Err(RangeError::Unexpected) => return Err(ApiError::bad(UNEXPECTED)),
    };
    if let Err(err) = st.core.celery.send(&task(from, to)).await {
        tracing::error!(error = %err, "bulk-claim: the job was not queued");
        return Err(ApiError::bad(UNEXPECTED));
    }
    Ok(envelope::ok_message(SCHEDULED))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
    }

    fn body(v: Value) -> Body {
        let Value::Object(data) = v else { panic!("an object") };
        Body::from_json(data)
    }

    #[test]
    fn the_range_defaults_and_checks_its_order() {
        assert_eq!(range(&body(json!({})), day(24)), Ok((day(24), day(24))));
        assert_eq!(range(&body(json!({"date_from": "2026-12-01"})), day(24)), Ok((day(1), day(24))));
        assert_eq!(range(&body(json!({"date_to": "2026-12-25"})), day(24)), Ok((day(24), day(25))));
        assert_eq!(
            range(&body(json!({"date_from": "2026-12-05", "date_to": "2026-12-05"})), day(24)),
            Ok((day(5), day(5)))
        );
        assert_eq!(
            range(&body(json!({"date_from": "2026-12-06", "date_to": "2026-12-05"})), day(24)),
            Err(RangeError::Refused(BAD_RANGE))
        );
        assert_eq!(range(&body(json!({"date_from": ""})), day(24)), Err(RangeError::Refused(BAD_DATE)));
        let nov = |d| NaiveDate::from_ymd_opt(2026, 11, d).unwrap();
        let jan = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        assert_eq!(range(&body(json!({"date_from": "2026-01-01"})), day(24)), Ok((jan, day(24))), "any range");
        assert_eq!((span(nov(23), day(24)), span(nov(24), day(24))), (Err(TOO_LONG), Ok(())));
        assert_eq!(span(day(24), nov(24)), Err(BAD_RANGE));
        assert_eq!(range(&body(json!({"date_to": null})), day(24)), Err(RangeError::Unexpected));
    }

    fn typed(ct: &'static str) -> HeaderMap {
        HeaderMap::from_iter([(axum::http::header::CONTENT_TYPE, HeaderValue::from_static(ct))])
    }

    /// The status and general message of a refused body.
    async fn answer(e: ApiError) -> (StatusCode, Value) {
        let res = e.into_response();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice::<Value>(&bytes).unwrap()["message"]["general"].clone())
    }

    #[tokio::test]
    async fn only_json_and_url_encoded_forms_are_read() {
        let form = read_body(&typed("application/x-www-form-urlencoded"), b"date_from=2026-12-01").unwrap();
        assert_eq!(form.get("date_from"), Some(&json!("2026-12-01")));
        assert!(read_body(&HeaderMap::new(), b"").unwrap().get("date_from").is_none(), "no body, no data");
        let multipart = read_body(&typed("multipart/form-data; boundary=b"), b"--b--\r\n").unwrap_err();
        assert_eq!(
            answer(multipart).await,
            (StatusCode::UNSUPPORTED_MEDIA_TYPE, json!(["Unsupported media type \"multipart/form-data\" in request."]))
        );
        let plain = read_body(&typed("text/plain"), b"date_from=2026-12-01").unwrap_err();
        assert_eq!(answer(plain).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        for bad in [&b"{"[..], b"[1]", b"null"] {
            let e = read_body(&typed("application/json"), bad).unwrap_err();
            assert_eq!(answer(e).await, (StatusCode::BAD_REQUEST, json!([UNEXPECTED])), "{bad:?}");
        }
    }

    #[test]
    fn a_refusal_names_the_challenge_only_without_a_login() {
        let anon = refused(false);
        assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(anon.headers()[WWW_AUTHENTICATE], "Bearer realm=\"api\"");
        let known = refused(true);
        assert_eq!(known.status(), StatusCode::FORBIDDEN);
        assert!(known.headers().get(WWW_AUTHENTICATE).is_none());
    }

    #[test]
    fn the_key_must_match_exactly() {
        let key = Secret::new("k-1");
        for sent in ["", "k-", "k-1 ", "K-1"] {
            let mut h = HeaderMap::new();
            h.insert(KEY_HEADER, sent.parse().unwrap());
            assert!(!key_matches(&h, Some(&key)), "{sent:?}");
        }
        let mut h = HeaderMap::new();
        h.insert(KEY_HEADER, "k-1".parse().unwrap());
        assert!(key_matches(&h, Some(&key)));
        assert!(!key_matches(&h, None), "no key configured refuses every call");
    }
}
