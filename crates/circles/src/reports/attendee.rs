//! `GET`, `POST` and `DELETE meeting/attendee-report/{meet_id}/`
//! (`LearningCircleAttendeeReportAPI`, views:592-690): an attendee who
//! joined reads, submits or withdraws their own report.
//!
//! A submit gives `#lc-attendee-report` (+2) and a withdrawal takes it
//! back, both through the shared karma helper in the same transaction
//! (W4-LC-10), under the caller's and the meeting's locks. The texts are
//! checked against their columns (W4-LC-3).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::Outbox;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::py;
use serde::Serialize;
use sqlx::MySqlExecutor;

use super::text;
use crate::CirclesState;
use crate::access::{self, now};
use crate::karma::ATTENDEE_REPORT;
use crate::meetings::attend::{NOT_JOINED, REPORTED};

/// No report to read or withdraw.
pub const NOT_REPORTED: &str = "You have not submitted the report";
/// The report read.
pub const FETCHED: &str = "Report fetched successfully";
/// Neither text sent.
pub const REPORT_REQUIRED: &str = "Please provide the report or report link";
/// Submitted.
pub const SUBMITTED: &str = "You have successfully submitted the report";
/// The minutes are in.
pub const LOCKED: &str = "The report has already been submitted by the Circle Meeting organizer";
/// Withdrawn.
pub const DELETED: &str = "You have successfully deleted the report";
/// The widest attendee report.
pub const REPORT_MAX: usize = 1000;
/// The widest report link.
pub const LINK_MAX: usize = 200;

/// The caller's attendee row of a meeting: a joined one first.
#[derive(Debug, sqlx::FromRow)]
struct Mine {
    id: String,
    is_joined: bool,
    is_report_submitted: bool,
    report_text: Option<String>,
    report_link: Option<String>,
}

#[derive(Serialize)]
struct Report {
    report: Option<String>,
    report_link: Option<String>,
}

/// The caller's joined row of `meet` (locked when `lock`), or the refusal.
async fn joined_row<'c>(exec: impl MySqlExecutor<'c>, meet: &str, user: &str, lock: bool) -> ApiResult<Mine> {
    let sql = format!(
        "SELECT id, is_joined, is_report_submitted, report_text, report_link FROM circle_meet_attendees \
         WHERE meet_id = ? AND user_id = ? ORDER BY is_joined DESC, is_report_submitted DESC, created_at, id LIMIT 1{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    let row: Option<Mine> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(meet).bind(user).fetch_optional(exec).await?;
    match row {
        Some(r) if r.is_joined => Ok(r),
        _ => Err(ApiError::bad(NOT_JOINED)),
    }
}

/// `GET meeting/attendee-report/{meet_id}/`.
pub async fn get(State(st): State<CirclesState>, user: AuthUser, Path(meet_id): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let m = access::meeting(pool, &meet_id).await?;
    let row = joined_row(pool, &m.id, user.id(), false).await?;
    if !row.is_report_submitted {
        return Err(ApiError::bad(NOT_REPORTED));
    }
    let body = Report { report: row.report_text, report_link: row.report_link };
    Ok(envelope::ok_with(&Message::general(FETCHED), &body))
}

/// `POST meeting/attendee-report/{meet_id}/`.
pub async fn submit(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(meet_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let me = user.id();
    let mut tx = access::begin(&st.core.pool, me).await?;
    let m = access::locked_meeting(&mut tx, &meet_id).await?;
    let row = joined_row(&mut *tx, &m.id, me, true).await?;
    if row.is_report_submitted {
        return Err(ApiError::bad(REPORTED));
    }
    let (report, link) = (body.get("report"), body.get("report_link"));
    if !report.is_some_and(py::truthy) && !link.is_some_and(py::truthy) {
        return Err(ApiError::bad(REPORT_REQUIRED));
    }
    let report = text("report", report, REPORT_MAX).map_err(ApiError::bad)?;
    let link = text("report_link", link, LINK_MAX).map_err(ApiError::bad)?;
    let at = now();
    sqlx::query(
        "UPDATE circle_meet_attendees SET is_report_submitted = 1, report_text = ?, report_link = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(report)
    .bind(link)
    .bind(at)
    .bind(&row.id)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new(&st.core);
    tasks::karma::award(&mut tx, Some(&mut out), &ATTENDEE_REPORT.grant(me, &m.id), &[me]).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message(SUBMITTED))
}

/// `DELETE meeting/attendee-report/{meet_id}/`.
pub async fn delete(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(meet_id): Path<String>,
) -> ApiResult<Response> {
    let me = user.id();
    let mut tx = access::begin(&st.core.pool, me).await?;
    let m = access::locked_meeting(&mut tx, &meet_id).await?;
    let row = joined_row(&mut *tx, &m.id, me, true).await?;
    if !row.is_report_submitted {
        return Err(ApiError::bad(NOT_REPORTED));
    }
    if m.is_report_submitted {
        return Err(ApiError::bad(LOCKED));
    }
    sqlx::query(
        "UPDATE circle_meet_attendees SET is_report_submitted = 0, report_text = NULL, report_link = NULL, \
         updated_at = ? WHERE id = ?",
    )
    .bind(now())
    .bind(&row.id)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new(&st.core);
    tasks::karma::remove(&mut tx, Some(&mut out), &ATTENDEE_REPORT.grant(me, &m.id), &[me]).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message(DELETED))
}
