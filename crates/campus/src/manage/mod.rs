//! The campus role writes of one college (`api/dashboard/campus/`, discovery B ops #19–#33): the student
//! type, the office transfers, the execom, its role directory and member search, and the campus mentor
//! nomination, under `/api/v1/dashboard/campus/`.
//!
//! | Route | Methods | Django view | Access | Module |
//! |---|---|---|---|---|
//! | `change-student-type/<member_id>/` | PATCH | `ChangeStudentTypeAPI` | CL, LE | [`student`] |
//! | `transfer-lead-role/`, `transfer-enabler-role/` | POST | `TransferLeadRoleAPI`, `TransferEnablerRoleAPI` | CL only (B-Q2) | [`transfer`] |
//! | `transfer-ig-role/` | GET, POST | `TransferIGRoleAPI` | CL, LE | [`chapter`] |
//! | `execom/` | GET, POST | `CampusExecomAPI` | GET staff; POST CL, LE | [`execom`], [`execom::assign`] |
//! | `execom/<member_id>/` | DELETE | `CampusExecomAPI.delete` | CL, LE | [`execom::remove`] |
//! | `execom/roles/` | GET, POST | `CampusExecomRoleAPI` | GET staff; POST CL, LE | [`execom::catalog`] |
//! | `execom/search/` | GET | `CampusUserSearchAPI` | staff | [`execom::search`] |
//! | `assign-mentor/` | POST | `AssignCampusMentorAPI` | CL, LE | [`mentor`] |
//!
//! `DELETE execom/` (#26) always answered 400 "member_id is required", and `GET`/`POST execom/<id>/` (#27,
//! #28) always failed (W3-CMP-1): none is registered, so they answer 405 like every other missing method.
//!
//! **The caller's college** is their newest verified College link (Q-B1). **Staff** reads take
//! [`crate::college::staff_college`]; writes need [`Permission::CampusManage`]. **Who a write may name** is
//! a current member of the college ([`members::current`]): an active account whose campus is the college
//! and whose link there is not an alumnus's (see the confidential list). Every role change runs in one
//! transaction that locks the caller's and the named accounts first (ADR 0017), then the role links it
//! changes; it writes an audit row, and once committed it drops the changed users' cached roles and asks the
//! Discord bot to resync them ([`after`], B-Q7, W3-CMP-7).

pub mod chapter;
pub mod execom;
pub mod grant;
pub mod members;
pub mod mentor;
pub mod student;
pub mod transfer;

use axum::Router;
use axum::routing::{delete, get, patch, post};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::form::Body;
use platform::permission::Permission;
use serde_json::Value;

use crate::CampusState;
use crate::college::{self, NO_ORG};

/// The execom views' 400 for a caller without a (verified) college (Django's `events_views.py` text).
pub const HAS_NO_ORG: &str = "User has no organization";
/// Django's 400 for a transfer without its fields.
pub const MISSING: &str = "Required data is missing";
/// Django's 400 for a transfer to an unknown, suspended or erased account.
pub const NO_USER: &str = "Can't find the user";
/// Django's 400 for a transfer to someone who is not a current member of the college.
pub const NOT_IN_COLLEGE: &str = "Can't find the user in your college";
/// Django's 400 for a role the target holds already, or a transfer to oneself.
pub const HAS_ROLE: &str = "User already has this role.";
/// Django's 400 when the office's role row is missing.
pub const NO_ROLE: &str = "Can't find the role";

/// `path` under [`college::PREFIX`].
macro_rules! path {
    ($p:literal) => {
        concat!("/api/v1/dashboard/campus/", $p)
    };
}

/// Every route; the methods Django could not answer are not registered (W3-CMP-1).
pub fn router() -> Router<CampusState> {
    Router::new()
        .route(path!("change-student-type/{member_id}/"), patch(student::change))
        .route(path!("transfer-lead-role/"), post(transfer::lead))
        .route(path!("transfer-enabler-role/"), post(transfer::enabler))
        .route(path!("transfer-ig-role/"), get(chapter::codes).post(chapter::transfer))
        .route(path!("execom/"), get(execom::list).post(execom::assign::assign))
        .route(path!("execom/roles/"), get(execom::catalog::list).post(execom::catalog::create))
        .route(path!("execom/search/"), get(execom::search::search))
        .route(path!("execom/{member_id}/"), delete(execom::remove::remove))
        .route(path!("assign-mentor/"), post(mentor::nominate))
}

/// The caller's college for a staff read of the execom pages: [`college::staff_college`], with the execom
/// views' wording of its 400 ([`HAS_NO_ORG`]).
///
/// # Errors
/// The refusals, or a failed query.
pub async fn staff_campus(st: &CampusState, user: &AuthUser) -> ApiResult<String> {
    college::staff_college(st, user).await.map_err(reworded)
}

/// [`college::NO_ORG`]'s 400 as [`HAS_NO_ORG`]; any other error as it is.
///
/// ```
/// use campus::manage::{HAS_NO_ORG, reworded};
/// use platform::envelope::ApiError;
/// let ApiError::BadRequest { message, .. } = reworded(ApiError::bad(campus::college::NO_ORG)) else { unreachable!() };
/// assert_eq!(message.general, [serde_json::json!(HAS_NO_ORG)]);
/// assert!(matches!(reworded(ApiError::bad("other")), ApiError::BadRequest { .. }));
/// assert!(matches!(reworded(ApiError::NotFound), ApiError::NotFound));
/// ```
pub fn reworded(e: ApiError) -> ApiError {
    match e {
        ApiError::BadRequest { message, .. } if message.general == [Value::from(NO_ORG)] => ApiError::bad(HAS_NO_ORG),
        e => e,
    }
}

/// The caller's college for an execom write: [`Permission::CampusManage`] first, then 400 [`HAS_NO_ORG`].
///
/// # Errors
/// The refusals, or a failed query.
pub async fn manager_campus(st: &CampusState, user: &AuthUser) -> ApiResult<String> {
    st.core.permissions.require(user, Permission::CampusManage).await?;
    has_college(st, user).await
}

/// The caller's college, or 400 [`HAS_NO_ORG`].
///
/// # Errors
/// The refusal, or a failed query.
pub async fn has_college(st: &CampusState, user: &AuthUser) -> ApiResult<String> {
    college::college_of(st, user).await?.ok_or_else(|| ApiError::bad(HAS_NO_ORG))
}

/// `request.data.get(key)` as Django's views read it: `None` when missing or `null`, a string's text, and
/// Python's `str()` of any other value.
///
/// ```
/// use campus::manage::field;
/// use platform::form::Body;
/// let body = Body::from_json(serde_json::json!({"a": "x", "b": null, "c": 7, "d": ""}).as_object().unwrap().clone());
/// assert_eq!(field(&body, "a").as_deref(), Some("x"));
/// assert_eq!((field(&body, "b"), field(&body, "z")), (None, None));
/// assert_eq!(field(&body, "c").as_deref(), Some("7"));
/// assert_eq!(field(&body, "d").as_deref(), Some(""));
/// ```
pub fn field(body: &Body, key: &str) -> Option<String> {
    body.get(key).filter(|v| !v.is_null()).map(platform::py::to_str)
}

/// `request.data.get(key)` when it is truthy in Python (`if not value:` refuses it), as text.
///
/// ```
/// use campus::manage::truthy;
/// use platform::form::Body;
/// let body = Body::from_json(serde_json::json!({"a": "x", "b": "", "c": 0}).as_object().unwrap().clone());
/// assert_eq!(truthy(&body, "a").as_deref(), Some("x"));
/// assert_eq!((truthy(&body, "b"), truthy(&body, "c"), truthy(&body, "z")), (None, None, None));
/// ```
pub fn truthy(body: &Body, key: &str) -> Option<String> {
    body.truthy(key).map(platform::py::to_str)
}

/// After a committed role change of `users`: their cached roles are dropped here and in Django, and the
/// Discord bot is asked to resync each one's roles (the `user-role` update wave 2's verification sends).
pub async fn after(st: &CampusState, users: &[&str]) {
    st.core.permissions.invalidate_many(users).await;
    for user in users {
        st.core.webhooks.general_update("user-role", "update", &[user]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_path_is_under_the_campus_prefix() {
        assert_eq!(path!("execom/"), format!("{}execom/", college::PREFIX));
    }

    #[test]
    fn the_texts_are_djangos() {
        assert_eq!(
            [HAS_NO_ORG, MISSING, NO_USER, NOT_IN_COLLEGE, HAS_ROLE, NO_ROLE],
            [
                "User has no organization",
                "Required data is missing",
                "Can't find the user",
                "Can't find the user in your college",
                "User already has this role.",
                "Can't find the role",
            ]
        );
        assert_ne!(HAS_NO_ORG, NO_ORG, "the two Django spellings stay apart");
    }
}
