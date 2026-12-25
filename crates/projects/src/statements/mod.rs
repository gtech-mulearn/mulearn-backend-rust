//! Problem statements (`api/dashboard/problem_statement/`): companies and
//! Admins write them, learners try them and submit a solution link.
//!
//! | Route (`dashboard/problem-statements/…`) | Methods | Access | Django |
//! |---|---|---|---|
//! | `company/`, `company/{id}/` | GET, POST; GET, PATCH, DELETE | `company.workspace` and the caller's verified company | `CompanyProblemStatementListAPI`, `…DetailAPI` |
//! | `company/{id}/publish/`, `…/unpublish/`, `…/interactions/` | POST; POST; GET | as above | `CompanyProblemStatementPublishAPI`, `…UnpublishAPI`, `…InteractionsAPI` |
//! | `admin/…` (the same five) | as above | `problem_statement.admin` | `AdminProblemStatement…API` |
//! | `admin/{id}/interactions/{user_id}/` | DELETE | `problem_statement.admin` | `AdminProblemStatementInteractionDetailAPI` |
//! | `` (the prefix), `{id}/` | GET | public; a login adds `my_interaction` | `ProblemStatementListAPI`, `ProblemStatementDetailAPI` |
//! | `{id}/interaction/`, `{id}/interaction/counts/` | GET, PUT, DELETE; GET | login | `ProblemStatementInteractionAPI`, `…CountsAPI` |
//! | `{id}/submission/` | PUT, DELETE | login | `ProblemStatementSubmissionAPI` |
//!
//! Every write that depends on a statement's status or deadline locks its
//! row first and checks the value it reads there, as Django does; a company
//! caller's ownership is checked again on the locked row. Learners never
//! see, and cannot start on, a company's statement while the company is not
//! verified or is deleted (W4-PRJ-8). Filter values are matched without
//! regard to case (W4-PRJ-9).

mod form;
mod interact;
mod learner;
mod manage;
mod relink;
mod rows;
mod scope;
mod status;

use axum::Router;
use axum::routing::{delete, get, post, put};
use chrono::NaiveDateTime;
use platform::envelope::{ApiError, Message};
use sqlx::MySqlConnection;

use crate::ProjectsState;

pub use form::{Deadline, Fields, LinkField, MAX_SKILLS, clean_skills};
pub use relink::{Relink, relinked};
pub use rows::{View, company, creator, is_open};
pub use scope::Company;
pub use status::{Change, refusal};

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/problem-statements";

/// Django's `not_found()` text.
pub const NOT_FOUND: &str = "Problem statement not found.";

/// `ProblemStatement.Status.PUBLISHED`.
pub const PUBLISHED: &str = "Published";

/// The interaction statuses, in `ProblemStatementInteraction.Status` order.
pub const INTERACTION_STATUSES: [&str; 2] = ["Trying", "Submitted"];

/// The statement sources (`ProblemStatement.Source`).
pub const SOURCES: [&str; 3] = ["company", "mulearn", "community"];

/// A learner may see the statement: not a company's, or one of a company
/// that is verified and not deleted (W4-PRJ-8). Needs `ps` and `co`
/// (`company` joined on `ps.company_id`).
pub const LIVE: &str =
    "(ps.source <> 'company' OR (co.id IS NOT NULL AND co.status = 'verified' AND co.deleted_at IS NULL))";

/// Django's 404 "Problem statement not found.".
pub fn not_found() -> ApiError {
    ApiError::NotFoundText(NOT_FOUND.into())
}

/// `failure(text, 409)`.
pub fn conflict(text: &str) -> ApiError {
    ApiError::Conflict(Box::new(Message::general(text)))
}

/// `deadline_passed`: a deadline at or before `now`.
///
/// ```
/// use chrono::NaiveDate;
/// use projects::statements::deadline_passed;
/// let at = |h| NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(h, 0, 0).unwrap();
/// assert!(deadline_passed(Some(at(10)), at(10)));
/// assert!(!deadline_passed(Some(at(11)), at(10)));
/// assert!(!deadline_passed(None, at(10)));
/// ```
pub fn deadline_passed(deadline: Option<NaiveDateTime>, now: NaiveDateTime) -> bool {
    deadline.is_some_and(|d| d <= now)
}

/// What a locked statement row holds.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Locked {
    /// `id`.
    pub id: String,
    /// `title`.
    pub title: String,
    /// `status`.
    pub status: String,
    /// `deadline`.
    pub deadline: Option<NaiveDateTime>,
    /// `company_id`.
    pub company_id: Option<String>,
    /// `community_id`.
    pub community_id: Option<String>,
    /// `on_behalf_of`.
    pub on_behalf_of: Option<String>,
}

const LOCK: &str = "SELECT ps.id, ps.title, CAST(ps.status AS CHAR) AS status, ps.deadline, ps.company_id,
                           ps.community_id, ps.on_behalf_of
                      FROM problem_statement ps LEFT JOIN company co ON co.id = ps.company_id WHERE ps.id = ?";

/// `lock_statement`: the row locked, inside the caller's transaction;
/// `owner` (a company caller's company) must still own it.
///
/// # Errors
/// A database error.
pub async fn lock(conn: &mut MySqlConnection, id: &str, owner: Option<&str>) -> sqlx::Result<Option<Locked>> {
    let sql = match owner {
        Some(_) => format!("{LOCK} AND ps.company_id = ? FOR UPDATE OF ps"),
        None => format!("{LOCK} FOR UPDATE OF ps"),
    };
    let q = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id);
    let q = match owner {
        Some(o) => q.bind(o),
        None => q,
    };
    q.fetch_optional(conn).await
}

/// `_lock_open_statement`'s row: locked, published and one a learner may
/// see, else `None`.
///
/// # Errors
/// A database error.
pub async fn lock_published(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Locked>> {
    let sql = format!("{LOCK} AND ps.status = 'Published' AND {LIVE} FOR UPDATE OF ps");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await
}

/// Every problem statement route.
pub fn router() -> Router<ProjectsState> {
    let p = PREFIX;
    Router::new()
        .route(&format!("{p}/company/"), get(manage::list::<false>).post(manage::create::<false>))
        .route(
            &format!("{p}/company/{{id}}/"),
            get(manage::one::<false>).patch(relink::update::<false>).delete(manage::remove::<false>),
        )
        .route(&format!("{p}/company/{{id}}/publish/"), post(status::publish::<false>))
        .route(&format!("{p}/company/{{id}}/unpublish/"), post(status::unpublish::<false>))
        .route(&format!("{p}/company/{{id}}/interactions/"), get(status::interactions::<false>))
        .route(&format!("{p}/admin/"), get(manage::list::<true>).post(manage::create::<true>))
        .route(
            &format!("{p}/admin/{{id}}/"),
            get(manage::one::<true>).patch(relink::update::<true>).delete(manage::remove::<true>),
        )
        .route(&format!("{p}/admin/{{id}}/publish/"), post(status::publish::<true>))
        .route(&format!("{p}/admin/{{id}}/unpublish/"), post(status::unpublish::<true>))
        .route(&format!("{p}/admin/{{id}}/interactions/"), get(status::interactions::<true>))
        .route(&format!("{p}/admin/{{id}}/interactions/{{user_id}}/"), delete(status::remove_interaction))
        .route(&format!("{p}/"), get(learner::list))
        .route(&format!("{p}/{{id}}/"), get(learner::one))
        .route(
            &format!("{p}/{{id}}/interaction/"),
            get(learner::interaction).put(interact::start).delete(interact::leave),
        )
        .route(&format!("{p}/{{id}}/interaction/counts/"), get(learner::counts))
        .route(&format!("{p}/{{id}}/submission/"), put(interact::submit).delete(interact::withdraw))
}
