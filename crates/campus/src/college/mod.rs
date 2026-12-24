//! The campus pages of one college (`api/dashboard/campus/`): its home, details, charts, student lists and
//! public face, read-only, under `/api/v1/dashboard/campus/`.
//!
//! | Route | Django view | Access | Module |
//! |---|---|---|---|
//! | `home-summary/`, `member-funnel/` | `CampusDashboardSummaryAPIView`, `CampusMemberFunnelAPIView` | login, own college | [`home`] |
//! | `circle-health/`, `recent-activity/` | `CampusCircleHealthAPIView`, `CampusRecentActivityAPIView` | login, own college | [`circles`] |
//! | `campus-list/` | `CampusListAPI` | login | [`charts`] |
//! | `student-level/`, `student-level/<org_id>/` | `CampusStudentInEachLevelAPI` | login: own college, any college | [`charts`] |
//! | `weekly-karma/`, `weekly-karma/<org_id>/` | `WeeklyKarmaAPI` | login: own college, any college | [`charts`] |
//! | `campus-details/` | `CampusDetailsAPI` | staff, own college | [`details`] |
//! | `student-details/`, `student-details/csv/` | `CampusStudentDetailsAPI`, `CampusStudentDetailsCSVAPI` | staff, own college | [`students`] |
//! | `students/<muid>/activity/` | `CampusStudentActivityAPI` | staff, own college | [`activity`] |
//! | `<org_id>/`, `<org_id>/karma-by-cluster/` | `CampusDetailsPublicAPI`, `CampusKarmaByClusterAPI` | login, any college | [`public`] |
//! | `<org_id>/leaderboard/` | `CampusStudentLeaderboardAPI` | login, any college; staff fields for its staff | [`leaderboard`] |
//!
//! Every route is GET only. `student-list/` always failed on Django (W3-CMP-2): it is registered with no
//! method, so it answers 405 and the `<org_id>/` routes never take it for a college id. Static paths win
//! over the `<org_id>/` routes, as Django listed those last.
//!
//! **The caller's college** is their newest verified College link ([`users::org_verify::campus_college`],
//! owner default Q-B1). **Staff** hold [`Permission::CampusRead`] or are approved campus mentors of their
//! college ([`scope::campus_mentor`]); anyone else gets 403 with Django's text (owner default B-Q9,
//! W3-CMP-17). Every count, sum, list and rank reads the college's members
//! ([`crate::scope::Scope::members`]); "active" is an approved karma log in the last [`ACTIVE_DAYS`] days
//! (B-Q9, W3-CMP-10).

pub mod activity;
pub mod campus;
pub mod charts;
pub mod circles;
pub mod details;
pub mod home;
pub mod leaderboard;
pub mod public;
pub mod sections;
pub mod student;
pub mod students;

use axum::Router;
use axum::routing::{MethodRouter, get};
use chrono::{Duration, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message};
use platform::permission::{Access, Permission};
use serde_json::{Map, Value, json};

use crate::CampusState;
use crate::scope;

/// Django's 400 for a caller without a (verified) college, on the pages that need one.
pub const NO_ORG: &str = "User have no organization";
/// Django's 404 text for a caller without a (verified) college, on the home pages.
pub const NOT_LINKED: &str = "User is not linked to a campus";
/// The `error_code` of that 404.
pub const CAMPUS_NOT_FOUND: &str = "CAMPUS_NOT_FOUND";
/// Django's 400 for an `<org_id>` that is not a College (`<org_id>/`, `student-level/`, `weekly-karma/`).
pub const NO_COLLEGE: &str = "College not found";
/// The same 400 on `<org_id>/leaderboard/` and `<org_id>/karma-by-cluster/`.
pub const NO_CAMPUS: &str = "Campus not found";
/// Days an approved karma log keeps its member "active" (owner default B-Q9).
pub const ACTIVE_DAYS: i64 = 30;

/// The prefix of every route.
pub const PREFIX: &str = "/api/v1/dashboard/campus/";

/// `path` under [`PREFIX`].
macro_rules! path {
    ($p:literal) => {
        concat!("/api/v1/dashboard/campus/", $p)
    };
}

/// The start of the "active" window at `now`.
///
/// ```
/// let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(9, 0, 0).unwrap();
/// assert_eq!(campus::college::active_since(now).to_string(), "2026-11-25 09:00:00");
/// ```
pub fn active_since(now: NaiveDateTime) -> NaiveDateTime {
    now - Duration::days(ACTIVE_DAYS)
}

/// The refusal of a caller who is not campus staff: 403, `statusCode` 403, Django's text (B-Q9).
pub fn not_staff() -> ApiError {
    ApiError::Forbidden(Permission::CampusRead.rule().refusal().to_owned())
}

/// The home pages' 404 for a caller without a college, with its `error_code`.
///
/// ```
/// use platform::envelope::ApiError;
/// let ApiError::Failure { status, message, .. } = campus::college::not_linked() else { unreachable!() };
/// assert_eq!((status, message.extra["error_code"].as_str()), (404, Some("CAMPUS_NOT_FOUND")));
/// ```
pub fn not_linked() -> ApiError {
    let mut extra = Map::new();
    extra.insert("error_code".into(), Value::from(CAMPUS_NOT_FOUND));
    ApiError::Failure {
        status: 404,
        message: Box::new(Message { general: vec![Value::from(NOT_LINKED)], extra }),
        response: Box::new(json!({})),
    }
}

/// The caller's college (Q-B1), `None` without a verified College link.
///
/// # Errors
/// A failed query.
pub async fn college_of(st: &CampusState, user: &AuthUser) -> ApiResult<Option<String>> {
    let mut conn = st.core.pool.acquire().await?;
    Ok(users::org_verify::campus_college(&mut conn, user.id()).await?)
}

/// The caller's college, or 400 [`NO_ORG`].
///
/// # Errors
/// The refusal, or a failed query.
pub async fn own_college(st: &CampusState, user: &AuthUser) -> ApiResult<String> {
    college_of(st, user).await?.ok_or_else(|| ApiError::bad(NO_ORG))
}

/// The caller's college for a staff page: 403 [`not_staff`] unless they hold [`Permission::CampusRead`] or
/// mentor their college, then 400 [`NO_ORG`] for a holder without a college (Django checked the role first).
///
/// # Errors
/// The refusals, or a failed query.
pub async fn staff_college(st: &CampusState, user: &AuthUser) -> ApiResult<String> {
    let staff = st.core.permissions.access(user, Permission::CampusRead).await? == Access::Everywhere;
    let mut conn = st.core.pool.acquire().await?;
    match users::org_verify::campus_college(&mut conn, user.id()).await? {
        Some(c) if staff || scope::campus_mentor(&mut conn, user.id(), &c).await? => Ok(c),
        None if staff => Err(ApiError::bad(NO_ORG)),
        _ => Err(not_staff()),
    }
}

/// Whether the caller is staff of `college`: it is their college, and they hold [`Permission::CampusRead`]
/// or mentor it (owner default B-Q3).
///
/// # Errors
/// A failed query.
pub async fn staff_of(st: &CampusState, user: &AuthUser, college: &str) -> ApiResult<bool> {
    let mut conn = st.core.pool.acquire().await?;
    if users::org_verify::campus_college(&mut conn, user.id()).await?.as_deref() != Some(college) {
        return Ok(false);
    }
    if st.core.permissions.access(user, Permission::CampusRead).await? == Access::Everywhere {
        return Ok(true);
    }
    Ok(scope::campus_mentor(&mut conn, user.id(), college).await?)
}

/// The College `org_id` names, as stored, or 400 `missing`.
///
/// # Errors
/// The refusal, or a failed query.
pub async fn college_named(st: &CampusState, org_id: &str, missing: &str) -> ApiResult<String> {
    let id: Option<String> = sqlx::query_scalar("SELECT id FROM organization WHERE id = ? AND org_type = 'College'")
        .bind(org_id)
        .fetch_optional(&st.core.pool)
        .await?;
    id.ok_or_else(|| ApiError::bad(missing))
}

/// Every route, GET only; `student-list/` has no method (W3-CMP-2).
pub fn router() -> Router<CampusState> {
    Router::new()
        .route(path!("home-summary/"), get(home::summary))
        .route(path!("member-funnel/"), get(home::funnel))
        .route(path!("circle-health/"), get(circles::health))
        .route(path!("recent-activity/"), get(circles::recent))
        .route(path!("campus-list/"), get(charts::campuses))
        .route(path!("campus-details/"), get(details::read))
        .route(path!("student-level/"), get(charts::own_levels))
        .route(path!("student-level/{org_id}/"), get(charts::levels))
        .route(path!("student-details/"), get(students::list))
        .route(path!("student-details/csv/"), get(students::csv))
        .route(path!("weekly-karma/"), get(charts::own_week))
        .route(path!("weekly-karma/{org_id}/"), get(charts::week))
        .route(path!("student-list/"), MethodRouter::new())
        .route(path!("students/{muid}/activity/"), get(activity::read))
        .route(path!("{org_id}/"), get(public::read))
        .route(path!("{org_id}/leaderboard/"), get(leaderboard::read))
        .route(path!("{org_id}/karma-by-cluster/"), get(public::clusters))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_carry_djangos_texts() {
        let ApiError::Forbidden(text) = not_staff() else { unreachable!() };
        assert_eq!(text, "You do not have the required role to access this page.");
        let ApiError::Failure { status, message, response } = not_linked() else { unreachable!() };
        assert_eq!(status, 404);
        assert_eq!(message.general, [Value::from(NOT_LINKED)]);
        assert_eq!(*response, json!({}));
    }

    #[test]
    fn every_path_is_under_the_prefix() {
        assert_eq!(path!("x/"), format!("{PREFIX}x/"));
    }
}
