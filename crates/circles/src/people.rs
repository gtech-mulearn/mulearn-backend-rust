//! People as the routes name and show them: the μID in a body (Django's
//! `User.objects.get(muid=...)`, which hides suspended accounts) and
//! profile pictures, looked up for a whole list at once (W4-LC-14).
//! Also the plain body values Django read with `request.data.get`.

use std::collections::HashMap;

use platform::Core;
use platform::envelope::{ApiError, ApiResult};
use platform::form::Body;
use platform::media::Picture;
use serde_json::Value;

/// No `muid` in the body.
pub const MUID_REQUIRED: &str = "muid is required";
/// No active account has that μID.
pub const NO_MUID: &str = "No user found with this muid";

/// The text of a body value Django used as a string: a string as sent, a
/// number as Python's `str`; anything else is no text.
///
/// ```
/// use circles::people::text_of;
/// use serde_json::json;
/// assert_eq!(text_of(&json!("ab")), Some("ab".into()));
/// assert_eq!(text_of(&json!(5)), Some("5".into()));
/// assert_eq!(text_of(&json!(true)), None);
/// assert_eq!(text_of(&json!({"a": 1})), None);
/// ```
pub fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `request.data.get(key)` when truthy, as text: `Ok(None)` when missing or
/// falsy, `Err(())` when truthy but not text.
///
/// ```
/// use circles::people::given;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = Body::from_json(json!({"a": "x", "b": "", "c": [1]}).as_object().unwrap().clone());
/// assert_eq!(given(&body, "a"), Ok(Some("x".into())));
/// assert_eq!(given(&body, "b"), Ok(None));
/// assert_eq!(given(&body, "z"), Ok(None));
/// assert_eq!(given(&body, "c"), Err(()));
/// ```
#[allow(clippy::result_unit_err)]
pub fn given(body: &Body, key: &str) -> Result<Option<String>, ()> {
    match body.get(key) {
        Some(v) if platform::py::truthy(v) => text_of(v).map(Some).ok_or(()),
        _ => Ok(None),
    }
}

/// The active account with this μID (case-insensitive, as MySQL compares).
///
/// # Errors
/// The query fails.
pub async fn by_muid<'c>(exec: impl sqlx::MySqlExecutor<'c>, muid: &str) -> sqlx::Result<Option<String>> {
    let sql =
        concat!("SELECT u.id FROM `user` u WHERE u.muid = ? AND ", platform::active_user!(), " ORDER BY u.id LIMIT 1");
    sqlx::query_scalar(sql).bind(muid).fetch_optional(exec).await
}

/// The account a body's `muid` names, with Django's two refusals.
///
/// # Errors
/// No `muid`, no such active account, or the query fails.
pub async fn target<'c>(exec: impl sqlx::MySqlExecutor<'c>, body: &Body) -> ApiResult<String> {
    let muid = match given(body, "muid") {
        Ok(Some(muid)) => muid,
        Ok(None) => return Err(ApiError::bad(MUID_REQUIRED)),
        Err(()) => return Err(ApiError::bad(NO_MUID)),
    };
    by_muid(exec, &muid).await?.ok_or_else(|| ApiError::bad(NO_MUID))
}

/// The profile picture URL of each of `ids` (Django's `profile_pic`: the
/// file's URL when it exists), in one blocking task.
pub async fn pictures(core: &Core, ids: &[String]) -> HashMap<String, Option<String>> {
    let urls = core.media.urls(Picture::Profile, ids.to_vec()).await;
    ids.iter().cloned().zip(urls).collect()
}

/// A text a column holds at most `max` characters of (W4-LC-3: MySQL
/// refused longer ones with a 500); the refusal names the field.
///
/// ```
/// use circles::people::fits;
/// assert!(fits("report", "abc", 3).is_ok());
/// let err = fits("report", "abcd", 3).unwrap_err();
/// assert_eq!(err, "report: Ensure this field has no more than 3 characters.");
/// ```
///
/// # Errors
/// The text is longer.
pub fn fits(field: &str, text: &str, max: usize) -> Result<(), String> {
    if text.chars().count() > max {
        return Err(format!("{field}: Ensure this field has no more than {max} characters."));
    }
    Ok(())
}
