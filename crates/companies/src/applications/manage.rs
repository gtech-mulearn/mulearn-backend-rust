//! The company's side of applications: GET `jobs/{job_id}/applications/`
//! (and its second mount GET `jobs/{job_id}/apply/`, owner ruling Q10) and
//! PATCH `applications/{app_id}/status/` (Django `JobApplicationAPI.get`,
//! `ApplicationStatusAPI`, job_views.py:521-573).
//!
//! The owner and co-admins see the applicants of every job; a mentor only
//! those of their own jobs; only the owner and co-admins decide (owner
//! ruling Q1, W4-COM-24). A deleted job's applicants answer 404 (W4-COM-8).
//! The list is newest first, then by id, without a `sortBy`.
//!
//! A decision's `status` is matched ignoring case to the values a company
//! may set and stored as spelled there, so `rejected` needs a reason as
//! `Rejected` does (W4-COM-6). A selected application keeps its status.

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors, char_field};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use platform::time::{now_micros, py_isoformat_utc};
use serde_json::{Value, json};

use super::{TRACKED, Tracked, cover};
use crate::CompaniesState;
use crate::actor::{self, MANAGERS_ONLY};
use crate::jobs::form::choice;
use crate::jobs::{NOT_FOUND, visible, with_actor};

/// The statuses a company sets.
pub const SETTABLE: [&str; 6] = ["Pending", "In-Review", "Shortlisted", "Interview", "Rejected", "Selected"];
/// The fields `ApplicationTrackingSerializer` knows.
pub const FIELDS: [&str; 9] = [
    "id",
    "job",
    "applicant_name",
    "applicant_email",
    "resume_link",
    "cover_letter",
    "status",
    "rejection_reason",
    "applied_at",
];
/// An application the caller cannot decide (body code 404).
pub const NO_APPLICATION: &str = "Application not found or access denied.";
/// `sort_fields` of the list.
pub const SORT: SortMap = SortMap(&[("applied_at", &["a.applied_at"]), ("status", &["a.status"])]);

/// GET `jobs/{job_id}/applications/`.
pub async fn applicants(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(job_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let (job, a) = with_actor(&mut conn, user.id(), &job_id, false, NOT_FOUND).await?;
    drop(conn);
    if !visible(&a, &job, user.id()) {
        return Err(ApiError::coded(404, NOT_FOUND));
    }
    if !a.manages() && !job.by(user.id()) {
        return Err(ApiError::coded(403, MANAGERS_ONLY));
    }
    let mut w = Where::default();
    w.and("a.job_id = ?", [Arg::Str(job.id.clone())]);
    w.search(&["u.full_name", "a.status"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let count_from = "FROM user_job_application a JOIN `user` u ON u.id = a.user_id";
    let list =
        List { count_from, select: TRACKED, sort: SORT, tiebreak: "a.id", default_order: "a.applied_at DESC, a.id" };
    let page = list.fetch::<Tracked>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Tracked::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// A decision: the new status and reason, each when sent.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Decision {
    /// The canonical status.
    pub status: Option<&'static str>,
    /// The reason (`None` inside for null).
    pub reason: Option<Option<String>>,
}

/// Reads a decision on an application now in `current`.
///
/// # Errors
/// DRF's field errors.
pub fn decision(body: &Body, current: &str) -> Result<Decision, Errors> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&FIELDS)) {
        return Err(e);
    }
    let mut e = Errors::default();
    let mut d = Decision::default();
    if let Some(v) = body.get("status") {
        match char_field(v, &CharSpec::text(20)).and_then(|_| choice(v, &SETTABLE)) {
            Ok(s) => d.status = Some(s),
            Err(m) => e.add("status", m),
        }
    }
    if let Some(v) = body.get("rejection_reason") {
        match cover(v) {
            Ok(r) => d.reason = Some(r),
            Err(m) => e.add("rejection_reason", m),
        }
    }
    if !e.is_empty() {
        return Err(e);
    }
    if current.eq_ignore_ascii_case("Selected") && body.get("status").is_some() {
        e.add("status", "Cannot change the status of a selected application.");
    } else if d.status == Some("Rejected") && d.reason.clone().flatten().is_none_or(|r| r.is_empty()) {
        e.add("rejection_reason", "A rejection reason is required when rejecting an application.");
    }
    if e.is_empty() { Ok(d) } else { Err(e) }
}

/// PATCH `applications/{app_id}/status/`.
pub async fn status(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(app_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT a.user_id, CAST(a.status AS CHAR), j.company_id, j.title FROM user_job_application a
           JOIN company_jobs j ON j.id = a.job_id JOIN company c ON c.id = j.company_id
          WHERE a.id = ? AND c.status = 'verified' FOR UPDATE",
    )
    .bind(&app_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (applicant, current, company, title) = found.ok_or_else(|| ApiError::coded(404, NO_APPLICATION))?;
    let a = actor::require(&mut tx, user.id(), Some(&company), ApiError::coded(404, NO_APPLICATION)).await?;
    a.must_manage(MANAGERS_ONLY)?;
    let d = decision(&body, &current).map_err(Errors::into_message_error)?;
    let now = now_micros();
    sqlx::query(
        "UPDATE user_job_application SET status = COALESCE(?, status),
                rejection_reason = IF(?, ?, rejection_reason), updated_at = ? WHERE id = ?",
    )
    .bind(d.status)
    .bind(d.reason.is_some())
    .bind(d.reason.clone().flatten())
    .bind(now)
    .bind(&app_id)
    .execute(&mut *tx)
    .await?;
    let row: Tracked = sqlx::query_as(sqlx::AssertSqlSafe(format!("{TRACKED} WHERE a.id = ?")))
        .bind(&app_id)
        .fetch_one(&mut *tx)
        .await?;
    let occurrence = format!("{app_id}:{}", py_isoformat_utc(now));
    let dispatch = Dispatch::new(
        Kind::JobApplicationStatus,
        Audience::User(&applicant),
        json!({"job_title": title, "status": row.status}),
    )
    .about(&app_id)
    .occurrence(&occurrence)
    .by(user.id());
    let mut out = Outbox::new(&st.core);
    out.dispatch(&mut tx, &dispatch).await?;
    out.commit(tx).await?;
    Ok(ok_with(&Message::general("Application status updated successfully."), &row.json()))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_body as body;

    #[test]
    fn decisions_casefold_and_check_the_reason() {
        let e = decision(&body(json!({"status": "rejected"})), "Pending").unwrap_err();
        assert_eq!(e.0["rejection_reason"], json!(["A rejection reason is required when rejecting an application."]));
        let d = decision(&body(json!({"status": "shortlisted"})), "Pending").unwrap();
        assert_eq!(d.status, Some("Shortlisted"));
        let e = decision(&body(json!({"status": "Pending"})), "Selected").unwrap_err();
        assert_eq!(e.0["status"], json!(["Cannot change the status of a selected application."]));
        let e = decision(&body(json!({"status": "Withdrawn"})), "Pending").unwrap_err();
        assert_eq!(e.0["status"], json!(["\"Withdrawn\" is not a valid choice."]));
        let d = decision(&body(json!({"status": "Rejected", "rejection_reason": "No"})), "Pending").unwrap();
        assert_eq!(d.reason, Some(Some("No".into())));
        assert!(decision(&body(json!({"job": "x", "applicant_email": "y"})), "Selected").is_ok());
    }
}
