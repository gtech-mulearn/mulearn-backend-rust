//! The campus staff gate of the chapter, activity, social-link, showcase and session routes: Django's
//! `campus_staff_required` and `@role_required([CAMPUS_LEAD, LEAD_ENABLER])` with the caller's college
//! (`get_user_college_link`, `get_campus_context` in `api/dashboard/campus/dash_campus_helper.py`).
//!
//! Order of checks, as in Django: the token (403, `statusCode` 1000), the role, then the caller's college.
//!
//! - **Staff reads** ([`read`]) take [`Permission::CampusRead`] (a held Campus Lead, Lead Enabler or Enabler
//!   link) or an approved campus mentor grant for the caller's college ([`crate::scope::campus_mentor`]). A refusal is 403
//!   with Django's text (owner default B-Q9, W3-CMP-17; Django answered 400).
//! - **Writes** ([`manage`]) take [`Permission::CampusManage`] (Campus Lead or Lead Enabler; 403).
//! - **The college** is the caller's newest verified College link ([`users::org_verify::campus_college`],
//!   owner default Q-B1, W3-CMP-18). Without one each view keeps its own Django answer ([`NoCollege`]).
//!
//! The campus pages ([`crate::college::staff_college`]) and the execom pages ([`crate::manage::staff_campus`],
//! [`crate::manage::manager_campus`]) are this gate with their views' answers.

use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::{Access, Permission};
use sqlx::MySqlPool;

use crate::CampusState;

/// The prefix of every campus staff route, as text for `concat!`.
macro_rules! prefix {
    () => {
        "/api/v1/dashboard/campus/"
    };
}
pub(crate) use prefix;

/// Django's text for a caller without a college on the chapter, social-link and showcase views (the campus
/// pages' [`crate::college::NO_ORG`]).
pub use crate::college::NO_ORG as NO_ORG_HAVE;
/// `get_campus_context`'s 404 text (IGs, learning circles, analytics).
pub use crate::college::NOT_LINKED;
/// The events views' spelling of [`NO_ORG_HAVE`] (the execom views' [`crate::manage::HAS_NO_ORG`]).
pub use crate::manage::HAS_NO_ORG as NO_ORG_HAS;

/// What a view answers when the caller has no verified College link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoCollege {
    /// 400 [`NO_ORG_HAVE`].
    Have,
    /// 400 [`NO_ORG_HAS`].
    Has,
    /// 404 [`NOT_LINKED`] with `message.error_code` `CAMPUS_NOT_FOUND`, `statusCode` 404.
    Context,
}

impl NoCollege {
    /// The view's error.
    ///
    /// ```
    /// use campus::staff::NoCollege;
    /// use platform::envelope::ApiError;
    /// assert!(matches!(NoCollege::Context.error(), ApiError::Failure { status: 404, .. }));
    /// assert!(matches!(NoCollege::Has.error(), ApiError::BadRequest { .. }));
    /// ```
    pub fn error(self) -> ApiError {
        match self {
            Self::Have => ApiError::bad(NO_ORG_HAVE),
            Self::Has => ApiError::bad(NO_ORG_HAS),
            Self::Context => crate::college::not_linked(),
        }
    }
}

/// The caller's college: their newest verified College link.
///
/// # Errors
/// A failed query.
pub async fn college(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Option<String>> {
    let mut conn = pool.acquire().await?;
    users::org_verify::campus_college(&mut conn, user_id).await
}

/// A staff read: the caller's college once they hold [`Permission::CampusRead`] or are an approved campus
/// mentor of it.
///
/// # Errors
/// 403 for anyone else, the view's [`NoCollege`] answer, or a failed query.
pub async fn read(st: &CampusState, user: &AuthUser, none: NoCollege) -> ApiResult<String> {
    let staff = st.core.permissions.access(user, Permission::CampusRead).await? == Access::Everywhere;
    let college = college(&st.core.pool, user.id()).await?;
    if !staff {
        let mentor = match &college {
            Some(org) => crate::scope::campus_mentor(&mut *st.core.pool.acquire().await?, user.id(), org).await?,
            None => false,
        };
        if !mentor {
            return Err(ApiError::Forbidden(Permission::CampusRead.rule().refusal().to_owned()));
        }
    }
    college.ok_or_else(|| none.error())
}

/// A write: the caller's college once they hold [`Permission::CampusManage`].
///
/// # Errors
/// 403 without the permission, the view's [`NoCollege`] answer, or a failed query.
pub async fn manage(st: &CampusState, user: &AuthUser, none: NoCollege) -> ApiResult<String> {
    st.core.permissions.require(user, Permission::CampusManage).await?;
    college(&st.core.pool, user.id()).await?.ok_or_else(|| none.error())
}

#[cfg(test)]
mod tests {
    use platform::envelope::Message;
    use serde_json::{Value, json};

    use super::*;

    fn parts(err: ApiError) -> (u16, Message) {
        match err {
            ApiError::Failure { status, message, response } => {
                assert_eq!(*response, json!({}));
                (status, *message)
            }
            ApiError::BadRequest { message, response } => {
                assert_eq!(*response, json!({}));
                (400, *message)
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn each_view_keeps_its_own_answer() {
        let (status, message) = parts(NoCollege::Context.error());
        assert_eq!(status, 404);
        assert_eq!(message.general, [json!(NOT_LINKED)]);
        assert_eq!(Value::Object(message.extra), json!({"error_code": "CAMPUS_NOT_FOUND"}));
        assert_eq!(parts(NoCollege::Have.error()), (400, Message::general(NO_ORG_HAVE)));
        assert_eq!(parts(NoCollege::Has.error()), (400, Message::general(NO_ORG_HAS)));
    }
}
