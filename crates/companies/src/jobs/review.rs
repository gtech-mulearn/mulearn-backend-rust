//! The owner's review of a waiting posting: `jobs/{job_id}/approve/`,
//! `.../reject/` and `.../request-changes/` (Django `CompanyJobApproveAPI`,
//! `CompanyJobRejectAPI`, `CompanyJobRequestChangesAPI`,
//! job_views.py:293-448).
//!
//! The owner or a co-admin of the job's company decides; the author is told.
//! Approving clears `rejection_reason`, which held the revision note
//! (owner ruling Q6, W4-COM-4). A note or reason longer than the column's
//! 500 characters is refused (W4-COM-19: Django answered 500).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::Body;
use platform::py;
use platform::time::{now_micros, py_isoformat_utc, whole_second};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::{ACTIVE, Job, NEEDS_REVISION, PENDING, find};
use crate::CompaniesState;
use crate::actor;

/// Most characters of a note or reason (`rejection_reason` is varchar 500).
pub const MAX_NOTE: usize = 500;
/// A job that is not waiting.
pub const NOT_PENDING: &str = "Job is not pending approval.";

/// The trimmed text of `key`; none when absent, blank or not text.
pub fn note(body: &Body, key: &str) -> Option<String> {
    body.get(key).and_then(Value::as_str).map(|s| py::strip(s).to_owned()).filter(|s| !s.is_empty())
}

/// A required note of at most [`MAX_NOTE`] characters.
///
/// ```
/// use companies::jobs::review::bounded;
/// assert_eq!(bounded(Some("ok".into()), "need").unwrap(), "ok");
/// assert!(bounded(None, "need").is_err());
/// assert!(bounded(Some("x".repeat(501)), "need").is_err());
/// ```
///
/// # Errors
/// `missing` (400) without a note, or the length refusal.
pub fn bounded(text: Option<String>, missing: &str) -> ApiResult<String> {
    let text = text.ok_or_else(|| ApiError::bad(missing))?;
    if text.chars().count() > MAX_NOTE {
        return Err(ApiError::bad(format!("Ensure this field has no more than {MAX_NOTE} characters.")));
    }
    Ok(text)
}

/// The locked job and whether the caller manages its company; `None` for
/// an unknown job.
async fn reviewed(conn: &mut MySqlConnection, user_id: &str, job_id: &str) -> sqlx::Result<Option<(Job, bool)>> {
    let Some(job) = find(conn, job_id, true).await? else { return Ok(None) };
    let manages = actor::resolve(conn, user_id, Some(&job.company_id)).await?.is_some_and(|a| a.manages());
    Ok(Some((job, manages)))
}

/// Tells the author of `job`, when there is one.
async fn tell(
    conn: &mut MySqlConnection,
    out: &mut Outbox,
    job: &Job,
    kind: Kind,
    context: Value,
    occurrence: &str,
    actor: &str,
) -> sqlx::Result<()> {
    if let Some(author) = &job.created_by {
        let d = Dispatch::new(kind, Audience::User(author), context).about(&job.id).occurrence(occurrence).by(actor);
        out.dispatch(conn, &d).await?;
    }
    Ok(())
}

/// `POST jobs/{job_id}/approve/`.
pub async fn approve(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(job_id): Path<String>,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let (job, manages) =
        reviewed(&mut tx, user.id(), &job_id).await?.ok_or_else(|| ApiError::coded(404, "Job not found."))?;
    if !manages {
        return Err(ApiError::coded(403, "You are not authorized to approve this job."));
    }
    if job.by(user.id()) {
        return Err(ApiError::coded(403, "You cannot approve your own job posting."));
    }
    if !job.is(PENDING) {
        return Err(ApiError::bad(NOT_PENDING));
    }
    let now = now_micros();
    sqlx::query(
        "UPDATE company_jobs SET status = ?, approved_by = ?, approved_at = ?, rejection_reason = NULL,
                updated_at = ?, updated_by = ? WHERE id = ?",
    )
    .bind(ACTIVE)
    .bind(user.id())
    // `approved_at` is Django's whole second; `updated_at` is `auto_now`.
    .bind(whole_second(now))
    .bind(now)
    .bind(user.id())
    .bind(&job.id)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new(&st.core);
    let context = json!({"job_title": job.title});
    let at = py_isoformat_utc(whole_second(now));
    tell(&mut tx, &mut out, &job, Kind::JobApproved, context, &at, user.id()).await?;
    out.commit(tx).await?;
    Ok(ok_message("Job approved and published successfully."))
}

/// `POST jobs/{job_id}/request-changes/`.
pub async fn request_changes(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(job_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let text = bounded(note(&body, "note"), "A revision note is required.")?;
    let mut tx = st.core.pool.begin().await?;
    let missing = || ApiError::coded(404, "Job not found or not pending approval.");
    let (job, manages) =
        reviewed(&mut tx, user.id(), &job_id).await?.filter(|(j, _)| j.is(PENDING)).ok_or_else(missing)?;
    if !manages {
        return Err(ApiError::coded(403, "Only the company owner can request changes."));
    }
    let now = now_micros();
    sqlx::query(
        "UPDATE company_jobs SET status = ?, rejection_reason = ?, updated_at = ?, updated_by = ? WHERE id = ?",
    )
    .bind(NEEDS_REVISION)
    .bind(&text)
    .bind(now)
    .bind(user.id())
    .bind(&job.id)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new(&st.core);
    let occurrence = format!("revision:{}", py_isoformat_utc(now));
    let context = json!({"job_title": job.title, "note": text});
    tell(&mut tx, &mut out, &job, Kind::JobNeedsRevision, context, &occurrence, user.id()).await?;
    out.commit(tx).await?;
    Ok(ok_message("Revision requested. Mentor notified."))
}

/// `POST jobs/{job_id}/reject/`.
pub async fn reject(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(job_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let reason = bounded(note(&body, "reason"), "A rejection reason is required.")?;
    let mut tx = st.core.pool.begin().await?;
    let (job, manages) =
        reviewed(&mut tx, user.id(), &job_id).await?.ok_or_else(|| ApiError::coded(404, "Job not found."))?;
    if !manages {
        return Err(ApiError::coded(403, "You are not authorized to reject this job."));
    }
    if !job.is(PENDING) {
        return Err(ApiError::bad(NOT_PENDING));
    }
    let now = now_micros();
    sqlx::query("UPDATE company_jobs SET status = 'Rejected', rejection_reason = ?, updated_at = ?, updated_by = ? WHERE id = ?")
        .bind(&reason)
        .bind(now)
        .bind(user.id())
        .bind(&job.id)
        .execute(&mut *tx)
        .await?;
    let mut out = Outbox::new(&st.core);
    let context = json!({"job_title": job.title, "reason": reason});
    tell(&mut tx, &mut out, &job, Kind::JobRejected, context, "1", user.id()).await?;
    out.commit(tx).await?;
    Ok(ok_message("Job rejected successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_trimmed_text() {
        let body = Body::from_json(json!({"note": "  fix it ", "n": 5}).as_object().unwrap().clone());
        assert_eq!(note(&body, "note").as_deref(), Some("fix it"));
        assert_eq!(note(&body, "n"), None);
        assert_eq!(note(&body, "missing"), None);
        assert_eq!(bounded(Some("x".repeat(500)), "m").unwrap().len(), 500);
    }
}
