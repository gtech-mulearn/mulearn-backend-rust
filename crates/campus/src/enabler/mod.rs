//! The enabler workspace (`api/dashboard/enabler/enabler_views.py`): eight method routes on five paths under
//! `/api/v1/dashboard/enabler/`, for verified Enablers and Lead Enablers.
//!
//! | Route | Methods | Django view | Module |
//! |---|---|---|---|
//! | `home-summary/` | GET | `EnablerHomeSummaryAPI` | [`summary`] |
//! | `reports/` | GET | `EnablerReportsAPI` | [`summary`] |
//! | `campuses/` | GET | `EnablerCampusListAPI` | [`campuses`] |
//! | `campuses/<campus_id>/review/` | GET | `EnablerCampusReviewAPI` | [`campuses`] |
//! | `campuses/<campus_id>/notes/` | GET, POST, PATCH, DELETE | `EnablerCampusNoteAPI` | [`notes`] |
//!
//! Order of checks, as in Django: the token (403, `statusCode` 1000), the role
//! ([`Permission::EnablerWorkspace`], owner default E-Q1: a verified, active Enabler or Lead Enabler link; 403),
//! then the route's own checks. A Lead Enabler has exactly an Enabler's powers here.
//!
//! **The caller's campuses** are the colleges of every verified College link they hold
//! ([`Scope::Assigned`], owner default E-Q2, W3-ENH-4). Their **students** are the members of those
//! colleges ([`Scope::members`], owner default E-Q3: verified links of active accounts, each person once), the
//! caller left out (W3-ENH-2, W3-ENH-3).

pub mod campuses;
pub mod notes;
pub mod summary;

use axum::Router;
use axum::routing::get;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::permission::Permission;

use crate::CampusState;
use crate::scope::Scope;

/// Django's 400 for a campus the caller is not assigned to.
pub const NOT_ASSIGNED: &str = "Not assigned to this campus";

/// The prefix of every route, as text for `concat!`.
macro_rules! prefix {
    () => {
        "/api/v1/dashboard/enabler/"
    };
}

/// `home-summary/`.
pub const SUMMARY_PATH: &str = concat!(prefix!(), "home-summary/");
/// `reports/`.
pub const REPORTS_PATH: &str = concat!(prefix!(), "reports/");
/// `campuses/`.
pub const CAMPUSES_PATH: &str = concat!(prefix!(), "campuses/");
/// `campuses/<campus_id>/review/`.
pub const REVIEW_PATH: &str = concat!(prefix!(), "campuses/{campus_id}/review/");
/// `campuses/<campus_id>/notes/`.
pub const NOTES_PATH: &str = concat!(prefix!(), "campuses/{campus_id}/notes/");

/// The caller's campuses: 403 without [`Permission::EnablerWorkspace`].
///
/// # Errors
/// The refusal, or a failed role lookup.
pub async fn gate(st: &CampusState, user: &AuthUser) -> ApiResult<Scope> {
    st.core.permissions.require(user, Permission::EnablerWorkspace).await?;
    Ok(Scope::Assigned(user.id().to_owned()))
}

/// The workspace's routes; only the methods Django serves (any other answers 405).
pub fn router() -> Router<CampusState> {
    Router::new()
        .route(SUMMARY_PATH, get(summary::home))
        .route(REPORTS_PATH, get(summary::reports))
        .route(CAMPUSES_PATH, get(campuses::list))
        .route(REVIEW_PATH, get(campuses::review))
        .route(
            NOTES_PATH,
            get(notes::list).post(notes::write::add).patch(notes::write::edit).delete(notes::write::remove),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_route_is_under_the_enabler_prefix() {
        let paths = [SUMMARY_PATH, REPORTS_PATH, CAMPUSES_PATH, REVIEW_PATH, NOTES_PATH];
        for path in paths {
            assert!(path.starts_with("/api/v1/dashboard/enabler/") && path.ends_with('/'), "{path}");
        }
        assert_eq!(REVIEW_PATH, "/api/v1/dashboard/enabler/campuses/{campus_id}/review/");
        assert_eq!(NOTES_PATH, "/api/v1/dashboard/enabler/campuses/{campus_id}/notes/");
    }
}
