//! What the part 2 staff routes share: Django's refusal texts, the two ways
//! a route finds its caller's company through [`actor`], and the
//! duplicate-key test of a check-then-insert (W4-COM-13).

use platform::envelope::{ApiError, ApiResult, Message};
use serde_json::{Map, Value};
use sqlx::MySqlPool;

use crate::actor::{self, Actor};

/// A read refused to a caller with no company (body code 403).
pub const NO_PROFILE: &str = "Access denied. Verified company profile required.";
/// The analytics' and feedback's refusal (body code 404).
pub const NOT_FOUND: &str = crate::profile::NOT_FOUND;
/// An owner-or-co-admin route refused (body code 403).
pub const MANAGERS: &str = "You must be the company owner or an accepted co-admin.";
/// A query number that does not parse (W4-COM-7; Django's text from the
/// talent-pool view).
pub const BAD_NUMBER: &str = "Invalid numeric filter value";
/// The most rows an unpaginated list returns, newest first (W4-COM-33).
pub const MAX_ROWS: u32 = 1000;

/// The staff actor of `raw`'s `company_id` on its own connection: `missing`
/// without a company, [`actor::MENTOR_INACTIVE`] for an inactive mentor.
///
/// # Errors
/// Those refusals, or a failed query.
pub async fn acting(pool: &MySqlPool, user_id: &str, raw: Option<&str>, missing: ApiError) -> ApiResult<Actor> {
    let mut conn = pool.acquire().await?;
    actor::require(&mut conn, user_id, actor::wanted(raw).as_deref(), missing).await
}

/// The owner or a co-admin, on its own connection ([`actor::manager`]).
///
/// # Errors
/// `refusal` (body code 403), or a failed query.
pub async fn managing(pool: &MySqlPool, user_id: &str, raw: Option<&str>, refusal: &str) -> ApiResult<Actor> {
    let mut conn = pool.acquire().await?;
    actor::manager(&mut conn, user_id, actor::wanted(raw).as_deref(), refusal).await
}

/// [`BAD_NUMBER`] with Django's `error_code`, as a plain 400.
///
/// ```
/// use platform::envelope::ApiError;
/// let ApiError::BadRequest { message, .. } = companies::staff::bad_number() else { unreachable!() };
/// assert_eq!(message.extra["error_code"], "INVALID_FILTER_VALUE");
/// ```
pub fn bad_number() -> ApiError {
    let mut extra = Map::new();
    extra.insert("error_code".into(), Value::from("INVALID_FILTER_VALUE"));
    let message = Message { general: vec![Value::from(BAD_NUMBER)], extra };
    ApiError::BadRequest { message: Box::new(message), response: Box::new(Value::Object(Map::new())) }
}

/// Whether a write failed on the unique key named `key`.
pub fn duplicate(err: &sqlx::Error, key: &str) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("23000") && db.message().contains(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_errors_are_not_duplicates() {
        assert!(!duplicate(&sqlx::Error::RowNotFound, "k"));
        assert_eq!(NOT_FOUND, "Company profile not found or access denied.");
    }
}
