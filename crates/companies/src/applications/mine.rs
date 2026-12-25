//! The applicant's side: GET `applications/me/`, DELETE
//! `applications/{app_id}/withdraw/` and PATCH
//! `applications/{app_id}/resubmit/` (Django `UserAppliedJobsAPI`,
//! `UserApplicationWithdrawAPI`, `UserApplicationResubmitAPI`,
//! job_views.py:607-705).
//!
//! The list shows applications to jobs that are not deleted, newest first
//! then by id without a `sortBy`, each with its job as the job board shows
//! it (`rejection_reason` of the job `null`, W4-COM-4; the job board's rules
//! and no eligibility). Rules and jobs load once per page.

use std::collections::HashMap;

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, Errors};
use platform::jobs::FROM;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where, fetch_in};
use platform::time::{drf_datetime, now_micros};
use serde_json::{Value, json};
use site::jobs::{JOINS, JobRow, Reasons, SELECT, render};

use super::apply::open_job;
use super::{NO_OPEN_JOB, links};
use crate::CompaniesState;

/// `sort_fields` of the list.
pub const SORT: SortMap = SortMap(&[("applied_at", &["a.applied_at"]), ("status", &["a.status"])]);

#[derive(sqlx::FromRow)]
struct Mine {
    id: String,
    job_id: String,
    resume_link: Option<String>,
    cover_letter: Option<String>,
    status: String,
    rejection_reason: Option<String>,
    applied_at: NaiveDateTime,
}

/// GET `applications/me/`.
pub async fn list(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let mut w = Where::default();
    w.and("a.user_id = ? AND j.is_deleted = 0", [Arg::Str(user.id().to_owned())]);
    w.search(&["j.title", "c.name", "a.status"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let from =
        "FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id JOIN company c ON c.id = j.company_id";
    let select = format!(
        "SELECT a.id, a.job_id, a.resume_link, a.cover_letter, CAST(a.status AS CHAR) AS status, a.rejection_reason,
                a.applied_at {from}"
    );
    let list = List {
        count_from: from,
        select: &select,
        sort: SORT,
        tiebreak: "a.id",
        default_order: "a.applied_at DESC, a.id",
    };
    let page = list.fetch::<Mine>(pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|m| m.job_id.as_str()).collect();
    let sql = format!("{SELECT} {FROM} {JOINS} WHERE j.id IN ({{ids}})");
    let jobs: Vec<JobRow> = fetch_in(pool, &sql, &[], &ids).await?;
    let rendered = render(pool, &jobs, None, Reasons::Hidden).await?;
    let by_id: HashMap<&str, &Value> = jobs.iter().map(|j| j.id.as_str()).zip(rendered.iter()).collect();
    let data: Vec<Value> = page
        .rows
        .iter()
        .map(|m| {
            json!({
                "id": m.id,
                "job": by_id.get(m.job_id.as_str()).copied().cloned().unwrap_or(Value::Null),
                "resume_link": m.resume_link,
                "cover_letter": m.cover_letter,
                "status": m.status,
                "rejection_reason": m.rejection_reason,
                "applied_at": drf_datetime(m.applied_at),
            })
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The caller's application `id`: its status and job; locked.
async fn own(conn: &mut sqlx::MySqlConnection, id: &str, user_id: &str) -> sqlx::Result<Option<(String, String)>> {
    sqlx::query_as(
        "SELECT CAST(status AS CHAR), job_id FROM user_job_application WHERE id = ? AND user_id = ? FOR UPDATE",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(conn)
    .await
}

/// DELETE `applications/{app_id}/withdraw/`.
pub async fn withdraw(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(app_id): Path<String>,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let (status, _) = own(&mut tx, &app_id, user.id())
        .await?
        .ok_or_else(|| ApiError::coded(404, "Application not found or you do not have permission to withdraw it."))?;
    if status.eq_ignore_ascii_case("Selected") {
        return Err(ApiError::coded(403, "A selected application cannot be withdrawn."));
    }
    sqlx::query("UPDATE user_job_application SET status = 'Withdrawn', updated_at = ? WHERE id = ?")
        .bind(now_micros())
        .bind(&app_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ok_message("Application withdrawn successfully."))
}

/// PATCH `applications/{app_id}/resubmit/`.
pub async fn resubmit(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(app_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let (status, job) = own(&mut tx, &app_id, user.id())
        .await?
        .ok_or_else(|| ApiError::coded(404, "Application not found or access denied."))?;
    if !["Rejected", "Withdrawn"].iter().any(|s| status.eq_ignore_ascii_case(s)) {
        return Err(ApiError::bad("Only rejected or withdrawn applications can be resubmitted."));
    }
    open_job(&mut tx, &job).await?.ok_or_else(|| ApiError::coded(404, NO_OPEN_JOB))?;
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&["resume_link", "cover_letter"])) {
        return Err(e.into_message_error());
    }
    let (resume_link, cover_letter) = links(&body, false).map_err(Errors::into_message_error)?;
    sqlx::query(
        "UPDATE user_job_application SET resume_link = IF(?, ?, resume_link), cover_letter = IF(?, ?, cover_letter),
                status = 'Pending', rejection_reason = NULL, updated_at = ? WHERE id = ?",
    )
    .bind(resume_link.is_some())
    .bind(resume_link.flatten())
    .bind(cover_letter.is_some())
    .bind(cover_letter.flatten())
    .bind(now_micros())
    .bind(&app_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ok_message("Application resubmitted successfully."))
}
