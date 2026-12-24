//! Learner home (`/api/v1/dashboard/home/learner/...`), Django's
//! `api/dashboard/home/views.py`.
//!
//! | Route | Methods | Login | Module |
//! |---|---|---|---|
//! | `learner/summary/` | GET | yes | [`summary`] (`LearnerDashboardSummaryAPIView`) |
//! | `learner/streak/` | GET | yes | [`streak`] (`LearnerStreakAPIView`) |
//!
//! Both show the caller's own numbers only: the user comes from the token.
//! The rank is the profile's ([`crate::karma::rank`], W3-ENH-12) and the
//! streak counts approved days ending today or yesterday (W3-ENH-11).

pub mod streak;
pub mod summary;

use platform::envelope::{ApiError, Message};
use serde_json::{Map, Value, json};

/// Django's refusal for an account suspended or erased after its token
/// state was cached: 401, `statusCode` 401, `User not found` and
/// `message.error_code: USER_NOT_FOUND`.
///
/// ```
/// use platform::envelope::ApiError;
/// let ApiError::Failure { status, message, .. } = profile::home::user_not_found() else { unreachable!() };
/// assert_eq!(status, 401);
/// assert_eq!(message.extra["error_code"], "USER_NOT_FOUND");
/// ```
pub fn user_not_found() -> ApiError {
    let mut extra = Map::new();
    extra.insert("error_code".into(), Value::from("USER_NOT_FOUND"));
    ApiError::Failure {
        status: 401,
        message: Box::new(Message { general: vec![Value::from(platform::db::NO_USER)], extra }),
        response: Box::new(json!({})),
    }
}
