//! `GET`, `POST` and `DELETE meeting/report/{meet_id}/`
//! (`LearningCircleReportAPI`, views:719-859): the minutes and the
//! attendees' approval. The meeting creator or a lead of its circle reads
//! them; only the meeting creator submits or withdraws them.
//!
//! A submit names at least two attendees who joined and reported, as an
//! object of user ids to `true` or `false` (W4-LC-3: Django took any
//! truthy value as approval and answered 500 to a list), and gives each
//! approved one `#lc-meet-report` (+5); a withdrawal takes it back. More
//! names than the meeting has attendees are refused before any lock, so
//! the lists stay bounded. Both
//! lock the users first, in id order, then the meeting (ADR 0017), and do
//! everything in one transaction.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::Outbox;
use platform::auth::AuthUser;
use platform::db::NO_USER;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::py;
use platform::sql::{Arg, fetch_in, query_in};
use serde::Serialize;
use serde_json::{Map, Value};
use sqlx::{MySql, MySqlPool, Transaction};

use super::text;
use crate::CirclesState;
use crate::access::{self, Meeting, now, standing};
use crate::karma::MEETING_REPORT;

/// A read by someone else.
pub const NOT_VIEWER: &str = "You do not have permission to view the report";
/// Read.
pub const FETCHED: &str = "Report fetched successfully";
/// A submit by someone else.
pub const NOT_SUBMITTER: &str = "You do not have permission to submit the report";
/// Submitted already.
pub const SUBMITTED_ALREADY: &str = "The report has already been submitted";
/// Fewer than two attendees.
pub const TOO_FEW: &str = "Need minimum of 2 attendees.";
/// `attendees` is not an object of booleans (W4-LC-3).
pub const SHAPE: &str = "attendees must map each attendee's user id to true or false.";
/// No minutes.
pub const REPORT_REQUIRED: &str = "Please provide the report";
/// An attendee who did not join.
pub const ABSENT: &str = "Attendee has not joined the Circle Meeting";
/// An attendee without a report.
pub const UNREPORTED: &str = "Attendee has not submitted the report";
/// Submitted.
pub const SUBMITTED: &str = "The report has been submitted successfully";
/// A withdrawal by someone else.
pub const NOT_DELETER: &str = "You do not have permission to delete the report";
/// Nothing to withdraw.
pub const NOT_SUBMITTED: &str = "The report has not been submitted";
/// Approved (never set, W4-LC-9).
pub const APPROVED: &str = "The report has been approved by the Learning Circle organizer";
/// Withdrawn.
pub const DELETED: &str = "The report has been deleted successfully";
/// The widest minutes.
pub const REPORT_MAX: usize = 1000;

#[derive(Serialize, sqlx::FromRow)]
struct Attendee {
    user_id: String,
    full_name: String,
    muid: String,
    is_lc_approved: bool,
    report: Option<String>,
    report_link: Option<String>,
}

#[derive(Serialize)]
#[expect(clippy::struct_field_names, reason = "the wire keys")]
struct Report {
    is_report_submitted: bool,
    report: Option<String>,
    attendees: Vec<Attendee>,
}

/// The attendees the minutes name: `{user_id: approved}` with at least two
/// entries, else the refusal, checked in Django's order.
///
/// ```
/// use circles::reports::meeting::{SHAPE, TOO_FEW, attendees};
/// use serde_json::json;
/// let two = json!({"a": true, "b": false});
/// assert_eq!(attendees(Some(&two)).unwrap().len(), 2);
/// assert_eq!(attendees(Some(&json!({"a": true}))).unwrap_err(), TOO_FEW);
/// assert_eq!(attendees(None).unwrap_err(), TOO_FEW);
/// assert_eq!(attendees(Some(&json!("a"))).unwrap_err(), TOO_FEW);
/// assert_eq!(attendees(Some(&json!(["a", "b"]))).unwrap_err(), SHAPE);
/// assert_eq!(attendees(Some(&json!({"a": true, "b": "false"}))).unwrap_err(), SHAPE);
/// assert_eq!(attendees(Some(&json!(5))).unwrap_err(), SHAPE);
/// ```
///
/// # Errors
/// [`TOO_FEW`] or [`SHAPE`].
pub fn attendees(value: Option<&Value>) -> Result<Vec<(String, bool)>, &'static str> {
    let Some(value) = value.filter(|v| py::truthy(v)) else { return Err(TOO_FEW) };
    let few = match value {
        Value::String(s) => s.chars().count() < 2,
        Value::Array(a) => a.len() < 2,
        Value::Object(o) => o.len() < 2,
        _ => false,
    };
    if few {
        return Err(TOO_FEW);
    }
    let map: &Map<String, Value> = value.as_object().ok_or(SHAPE)?;
    map.iter().map(|(id, v)| v.as_bool().map(|b| (id.clone(), b)).ok_or(SHAPE)).collect()
}

/// The meeting and whether `user` may read its report.
async fn readable(pool: &MySqlPool, meet_id: &str, user: &str) -> ApiResult<Meeting> {
    let m = access::meeting(pool, meet_id).await?;
    if m.created_by != user {
        let circle = access::circle(pool, &m.circle_id).await?;
        if !standing(pool, &circle, user).await?.leads() {
            return Err(ApiError::bad(NOT_VIEWER));
        }
    }
    Ok(m)
}

/// `GET meeting/report/{meet_id}/`.
pub async fn get(State(st): State<CirclesState>, user: AuthUser, Path(meet_id): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let m = readable(pool, &meet_id, user.id()).await?;
    let sql = format!(
        "SELECT a.user_id, u.full_name, u.muid, a.is_lc_approved, a.report_text AS report, a.report_link \
         FROM circle_meet_attendees a JOIN `user` u ON u.id = a.user_id WHERE a.meet_id = ? AND a.is_joined = 1 \
         AND {} ORDER BY a.created_at, a.id",
        platform::active_user!()
    );
    let attendees: Vec<Attendee> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&m.id).fetch_all(pool).await?;
    let body = Report { is_report_submitted: m.is_report_submitted, report: m.report_text, attendees };
    Ok(envelope::ok_with(&Message::general(FETCHED), &body))
}

/// A transaction with `users` and the caller locked in id order, then the
/// meeting `meet_id`, which the caller must have created.
async fn lock(
    pool: &MySqlPool,
    me: &str,
    users: &[&str],
    meet_id: &str,
    refusal: &'static str,
) -> ApiResult<(Transaction<'static, MySql>, Meeting)> {
    let mut tx = pool.begin().await?;
    let mut all: Vec<&str> = users.to_vec();
    all.push(me);
    platform::db::lock_users(&mut tx, &all).await?;
    if !platform::db::lock_user(&mut tx, me).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let m = access::locked_meeting(&mut tx, meet_id).await?;
    if m.created_by != me {
        return Err(ApiError::bad(refusal));
    }
    Ok((tx, m))
}

/// Of `ids`, the active attendees of `meet` with a joined row and with a
/// joined row that has its report in.
async fn attendance(tx: &mut Transaction<'_, MySql>, meet: &str, ids: &[&str]) -> sqlx::Result<Vec<(String, bool)>> {
    let sql = concat!(
        "SELECT a.user_id, CAST(MAX(a.is_report_submitted) AS SIGNED) = 1 FROM circle_meet_attendees a ",
        "JOIN `user` u ON u.id = a.user_id WHERE a.meet_id = ? AND a.is_joined = 1 AND ",
        platform::active_user!(),
        " AND a.user_id IN ({ids}) GROUP BY a.user_id"
    );
    fetch_in(&mut **tx, sql, &[Arg::Str(meet.to_owned())], ids).await
}

/// Sets `is_lc_approved` on the joined rows of `ids`.
async fn approve(tx: &mut Transaction<'_, MySql>, meet: &str, ids: &[&str], approved: bool) -> sqlx::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let sql = "UPDATE circle_meet_attendees SET is_lc_approved = ?, updated_at = ? WHERE meet_id = ? \
               AND is_joined = 1 AND user_id IN ({ids})";
    let before = [Arg::Bool(approved), Arg::Time(now()), Arg::Str(meet.to_owned())];
    query_in(sql, &before, ids).execute(&mut **tx).await.map(drop)
}

/// `POST meeting/report/{meet_id}/`.
pub async fn submit(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(meet_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let (pool, me) = (&st.core.pool, user.id());
    let m = access::meeting(pool, &meet_id).await?;
    if m.created_by != me {
        return Err(ApiError::bad(NOT_SUBMITTER));
    }
    if m.is_report_submitted {
        return Err(ApiError::bad(SUBMITTED_ALREADY));
    }
    let named = attendees(body.get("attendees")).map_err(ApiError::bad)?;
    if !body.get("report").is_some_and(py::truthy) {
        return Err(ApiError::bad(REPORT_REQUIRED));
    }
    let report = text("report", body.get("report"), REPORT_MAX).map_err(ApiError::bad)?;
    let joined: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT user_id) FROM circle_meet_attendees WHERE meet_id = ? AND is_joined = 1",
    )
    .bind(&m.id)
    .fetch_one(pool)
    .await?;
    if i64::try_from(named.len()).unwrap_or(i64::MAX) > joined {
        return Err(ApiError::bad(ABSENT));
    }
    let ids: Vec<&str> = named.iter().map(|(id, _)| id.as_str()).collect();
    let (mut tx, m) = lock(pool, me, &ids, &m.id, NOT_SUBMITTER).await?;
    if m.is_report_submitted {
        return Err(ApiError::bad(SUBMITTED_ALREADY));
    }
    let found: std::collections::HashMap<String, bool> = attendance(&mut tx, &m.id, &ids).await?.into_iter().collect();
    for id in &ids {
        match found.get(*id) {
            None => return Err(ApiError::bad(ABSENT)),
            Some(false) => return Err(ApiError::bad(UNREPORTED)),
            Some(true) => {}
        }
    }
    let (yes, no): (Vec<_>, Vec<_>) = named.iter().partition(|(_, approved)| *approved);
    let yes: Vec<&str> = yes.into_iter().map(|(id, _)| id.as_str()).collect();
    let no: Vec<&str> = no.into_iter().map(|(id, _)| id.as_str()).collect();
    approve(&mut tx, &m.id, &yes, true).await?;
    approve(&mut tx, &m.id, &no, false).await?;
    sqlx::query("UPDATE circle_meeting_log SET is_report_submitted = 1, report_text = ?, updated_at = ? WHERE id = ?")
        .bind(report)
        .bind(now())
        .bind(&m.id)
        .execute(&mut *tx)
        .await?;
    let mut out = Outbox::new(&st.core);
    if !yes.is_empty() {
        tasks::karma::award(&mut tx, Some(&mut out), &MEETING_REPORT.grant(me, &m.id), &yes).await?;
    }
    out.commit(tx).await?;
    Ok(envelope::ok_message(SUBMITTED))
}

/// The active attendees of `meet` whose joined row is approved.
async fn approved<'c>(exec: impl sqlx::MySqlExecutor<'c>, meet: &str) -> sqlx::Result<Vec<String>> {
    let sql = format!(
        "SELECT DISTINCT a.user_id FROM circle_meet_attendees a JOIN `user` u ON u.id = a.user_id \
         WHERE a.meet_id = ? AND a.is_joined = 1 AND a.is_lc_approved = 1 AND {} ORDER BY a.user_id",
        platform::active_user!()
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(meet).fetch_all(exec).await
}

/// `DELETE meeting/report/{meet_id}/`.
pub async fn delete(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(meet_id): Path<String>,
) -> ApiResult<Response> {
    let (pool, me) = (&st.core.pool, user.id());
    let m = access::meeting(pool, &meet_id).await?;
    if m.created_by != me {
        return Err(ApiError::bad(NOT_DELETER));
    }
    let before = approved(pool, &m.id).await?;
    let ids: Vec<&str> = before.iter().map(String::as_str).collect();
    let (mut tx, m) = lock(pool, me, &ids, &m.id, NOT_DELETER).await?;
    if !m.is_report_submitted {
        return Err(ApiError::bad(NOT_SUBMITTED));
    }
    if m.is_approved {
        return Err(ApiError::bad(APPROVED));
    }
    let now_approved = approved(&mut *tx, &m.id).await?;
    let ids: Vec<&str> = now_approved.iter().map(String::as_str).collect();
    sqlx::query(
        "UPDATE circle_meet_attendees SET is_lc_approved = 0, updated_at = ? WHERE meet_id = ? AND is_joined = 1",
    )
    .bind(now())
    .bind(&m.id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE circle_meeting_log SET is_report_submitted = 0, report_text = NULL, updated_at = ? WHERE id = ?",
    )
    .bind(now())
    .bind(&m.id)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new(&st.core);
    if !ids.is_empty() {
        tasks::karma::remove(&mut tx, Some(&mut out), &MEETING_REPORT.grant(me, &m.id), &ids).await?;
    }
    out.commit(tx).await?;
    Ok(envelope::ok_message(DELETED))
}
