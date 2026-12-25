//! POST `jobs/{job_id}/apply/` and POST `jobs/{job_id}/applications/`
//! (Django `JobApplicationAPI.post` and `JobApplicationSerializer`,
//! job_views.py:491-515, job_serializers.py:210-255).
//!
//! A suspended account cannot apply. The job must be open. Then, in
//! Django's order: the fields, an earlier application, the company's own
//! people (owner, co-admins and mentors of the company), and the first rule
//! the learner does not meet. Two applications at once leave one; the
//! other answers "already applied" (W4-COM-13: Django answered 500).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::Utc;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, Errors};
use platform::jobs::{FROM, LISTED};
use platform::time::now_micros;
use site::jobs::eligibility;
use sqlx::MySqlConnection;

use super::{NO_OPEN_JOB, links};
use crate::{CompaniesState, actor, lifecycle};

/// The fields `JobApplicationSerializer` knows (`id`, `job` and `status`
/// are read or set by the view).
pub const FIELDS: [&str; 5] = ["id", "job", "resume_link", "cover_letter", "status"];
/// A second application.
pub const ALREADY: &str = "You have already applied for this job.";
/// An application to one's own company.
pub const OWN_COMPANY: &str = "You cannot apply to your own company's job posting.";

/// The open job `id`'s company.
///
/// # Errors
/// A failed query.
pub async fn open_job(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<String>> {
    let sql = format!("SELECT j.company_id {FROM} WHERE j.id = ? AND {LISTED}");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).bind(Utc::now().naive_utc()).fetch_optional(conn).await
}

/// The first rule of job `id` that `user_id` does not meet.
///
/// # Errors
/// A failed query.
pub async fn unmet(
    conn: &mut MySqlConnection,
    pool: &sqlx::MySqlPool,
    user_id: &str,
    id: &str,
) -> sqlx::Result<Option<String>> {
    let rules: Vec<(String, String)> =
        sqlx::query_as("SELECT rule_type, rule_value FROM company_job_rules WHERE job_id = ? ORDER BY created_at, id")
            .bind(id)
            .fetch_all(conn)
            .await?;
    if rules.is_empty() {
        return Ok(None);
    }
    let skills: Vec<&str> = rules.iter().filter(|(t, _)| t == "skill").map(|(_, v)| v.as_str()).collect();
    let learner = eligibility::learner(pool, user_id, &skills).await?;
    Ok(rules.iter().find_map(|(t, v)| eligibility::evaluate(t, v, &learner).1))
}

/// `POST jobs/{job_id}/apply/`.
pub async fn apply(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(job_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut conn = st.core.pool.acquire().await?;
    let suspended: Option<bool> = sqlx::query_scalar("SELECT suspended_at IS NOT NULL FROM `user` WHERE id = ?")
        .bind(user.id())
        .fetch_optional(&mut *conn)
        .await?;
    if suspended == Some(true) {
        return Err(ApiError::coded(403, "Suspended accounts cannot apply to jobs."));
    }
    let company = open_job(&mut conn, &job_id).await?.ok_or_else(|| ApiError::coded(404, NO_OPEN_JOB))?;
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&FIELDS)) {
        return Err(e.into_message_error());
    }
    let (resume_link, cover_letter) = links(&body, true).map_err(Errors::into_message_error)?;
    let applied: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM user_job_application WHERE user_id = ? AND job_id = ? LIMIT 1")
            .bind(user.id())
            .bind(&job_id)
            .fetch_optional(&mut *conn)
            .await?;
    if applied.is_some() {
        return Err(lifecycle::non_field(ALREADY));
    }
    if actor::resolve(&mut conn, user.id(), Some(&company)).await?.is_some() {
        return Err(lifecycle::non_field(OWN_COMPANY));
    }
    if let Some(message) = unmet(&mut conn, &st.core.pool, user.id(), &job_id).await? {
        return Err(lifecycle::non_field(&message));
    }
    let now = now_micros();
    let inserted = sqlx::query(
        "INSERT INTO user_job_application (id, job_id, user_id, resume_link, cover_letter, status, applied_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 'Pending', ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&job_id)
    .bind(user.id())
    .bind(resume_link.flatten())
    .bind(cover_letter.flatten())
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await;
    match inserted {
        Ok(_) => Ok(ok_message("Application submitted successfully.")),
        Err(e) if e.as_database_error().is_some_and(sqlx::error::DatabaseError::is_unique_violation) => {
            Err(lifecycle::non_field(ALREADY))
        }
        Err(e) => Err(e.into()),
    }
}
