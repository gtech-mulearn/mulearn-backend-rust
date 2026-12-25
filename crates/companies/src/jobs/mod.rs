//! Job postings (Django job_views.py:31-450, :706-800).
//!
//! Who may do what (owner ruling Q1, W4-COM-24):
//!
//! | Action | Owner, co-admin | Active mentor | Inactive mentor |
//! |---|---|---|---|
//! | list, detail, analytics | every job | active jobs and their own | nothing |
//! | create | a draft | a posting for approval (at most 5 waiting) | nothing |
//! | edit | any job but a rejected one | their own draft, waiting or returned job; never to Active | nothing |
//! | delete, close, pending list, approve, reject, request changes | yes | no | nothing |
//!
//! A job route acts for the job's company: the caller must act for it
//! ([`actor::require`] with the job's company). An unknown job and a job of
//! a company the caller does not act for answer the same 404.

pub mod form;
pub mod read;
pub mod review;
pub mod stats;
pub mod write;

use platform::envelope::{ApiError, ApiResult};
use platform::jobs::FROM;
use serde_json::Value;
use site::jobs::{JOINS, JobRow, Reasons, SELECT, render};
use sqlx::{MySqlConnection, MySqlPool};

use crate::actor::{self, Actor};

/// A job the caller cannot see (body code 404).
pub const NOT_FOUND: &str = "Job not found or access denied.";
/// The status of a published job.
pub const ACTIVE: &str = "Active";
/// The status of a job waiting for the owner.
pub const PENDING: &str = "Pending Approval";
/// The status of a job sent back to its author.
pub const NEEDS_REVISION: &str = "Needs Revision";

/// A job as the routes check it.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Job {
    /// `id`.
    pub id: String,
    /// `company_id`.
    pub company_id: String,
    /// `created_by`.
    pub created_by: Option<String>,
    /// `status`, as the column spells it.
    pub status: String,
    /// `title`.
    pub title: String,
}

impl Job {
    /// `status` is `s` (MySQL compares enum values ignoring case).
    pub fn is(&self, s: &str) -> bool {
        self.status.eq_ignore_ascii_case(s)
    }

    /// Whether `user_id` created it.
    pub fn by(&self, user_id: &str) -> bool {
        self.created_by.as_deref() == Some(user_id)
    }
}

/// The job `id`, not deleted, of a verified company; locked when `lock`.
///
/// # Errors
/// A failed query.
pub async fn find(conn: &mut MySqlConnection, id: &str, lock: bool) -> sqlx::Result<Option<Job>> {
    let sql = format!(
        "SELECT j.id, j.company_id, j.created_by, CAST(j.status AS CHAR) AS status, j.title FROM company_jobs j
           JOIN company c ON c.id = j.company_id
          WHERE j.id = ? AND j.is_deleted = 0 AND c.status = 'verified'{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await
}

/// The job `id` and the caller's actor for its company; `missing` when
/// either is absent.
///
/// # Errors
/// `missing`, the inactive-mentor refusal, or a failed query.
pub async fn with_actor(
    conn: &mut MySqlConnection,
    user_id: &str,
    id: &str,
    lock: bool,
    missing: &str,
) -> ApiResult<(Job, Actor)> {
    let job = find(conn, id, lock).await?.ok_or_else(|| ApiError::coded(404, missing))?;
    let a = actor::require(conn, user_id, Some(&job.company_id), ApiError::coded(404, missing)).await?;
    Ok((job, a))
}

/// Whether `a` may see `job`: the owner and co-admins every job, a mentor
/// active jobs and their own.
pub fn visible(a: &Actor, job: &Job, user_id: &str) -> bool {
    a.manages() || job.is(ACTIVE) || job.by(user_id)
}

/// `JobListSerializer` of job `id` as the company sees it.
///
/// # Errors
/// A failed query.
pub async fn shown(pool: &MySqlPool, id: &str) -> sqlx::Result<Option<Value>> {
    let sql = format!("{SELECT} {FROM} {JOINS} WHERE j.id = ?");
    let row: Option<JobRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(pool).await?;
    let Some(row) = row else { return Ok(None) };
    Ok(render(pool, std::slice::from_ref(&row), None, Reasons::Shown).await?.pop())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{Company, Standing};

    fn job(status: &str, by: &str) -> Job {
        Job {
            id: "j".into(),
            company_id: "c".into(),
            created_by: Some(by.into()),
            status: status.into(),
            title: "T".into(),
        }
    }

    fn actor(standing: Standing) -> Actor {
        let company =
            Company { id: "c".into(), name: "C".into(), slug: "c".into(), owner_id: "o".into(), org_id: None };
        Actor { company, standing }
    }

    #[test]
    fn mentors_see_active_jobs_and_their_own() {
        let mentor = actor(Standing::Mentor);
        assert!(visible(&mentor, &job("Active", "x"), "m"));
        assert!(visible(&mentor, &job("Draft", "m"), "m"));
        assert!(!visible(&mentor, &job("Draft", "x"), "m"));
        assert!(visible(&actor(Standing::CoAdmin), &job("Draft", "x"), "m"));
        assert!(job("pending approval", "m").is(PENDING));
    }
}
