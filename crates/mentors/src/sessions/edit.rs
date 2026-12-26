//! The mentor's changes to their own sessions (Django
//! `MentorSessionUpdateAPI` and `MentorSessionCompleteAPI`,
//! session_views.py:93-241, `SessionUpdateSerializer`,
//! serializers.py:1298-1375): PATCH and DELETE `session/update/{id}/` and
//! POST `session/complete/{id}/`.
//!
//! Each locks the session row first. A COMPLETED session is never deleted;
//! deleting a SCHEDULED one tells its participants (owner decision Q5,
//! W4-MEN-14). Completion is one transaction, refused before the start, and
//! records no minutes for an empty span (W4-MEN-13).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::{NaiveDate, NaiveDateTime};
use notify::dispatch::Outbox;
use notify::write::Note;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, Errors};
use platform::sql::{Arg, execute};
use platform::time::{drf_datetime, now_micros};
use serde_json::json;
use sqlx::MySqlConnection;

use super::form::{self, START_BEFORE_END, general};
use super::{COMPLETED, NOT_FOUND, SCHEDULED};
use crate::{MentorsState, access, notes};

/// The session fields an edit reads, under the row lock.
#[derive(Debug, sqlx::FromRow)]
pub struct Own {
    /// Id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Description.
    pub description: Option<String>,
    /// Mode.
    pub mode: String,
    /// Start.
    pub starts_at: NaiveDateTime,
    /// End.
    pub ends_at: NaiveDateTime,
    /// Meeting link.
    pub meeting_link: Option<String>,
    /// Venue.
    pub venue: Option<String>,
    /// Mentee cap.
    pub max_participants: Option<i32>,
    /// Status.
    pub status: String,
    /// Part of a series.
    pub is_recurring: Option<bool>,
    /// The series' first session.
    pub parent_session_id: Option<String>,
}

/// Locks the caller's live session `id`, or Django's 404.
///
/// # Errors
/// The 404, or a failed query.
pub async fn lock_own(conn: &mut MySqlConnection, id: &str, user_id: &str) -> ApiResult<Own> {
    let found: Option<Own> = sqlx::query_as(
        "SELECT id, title, description, mode, starts_at, ends_at, meeting_link, venue, max_participants, status, \
         is_recurring, parent_session_id FROM mentorship_session WHERE id = ? AND created_by = ? AND is_deleted = 0 \
         FOR UPDATE",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(conn)
    .await?;
    found.ok_or_else(|| ApiError::coded(404, NOT_FOUND))
}

/// The fields a series shares (`propagate_fields`).
const SHARED: [&str; 6] = ["title", "description", "mode", "venue", "meeting_link", "max_participants"];

/// The keys of `SessionUpdateSerializer`, with the view's `apply_to_series`.
pub const UPDATE_KEYS: &[&str] = &[
    "title",
    "description",
    "mode",
    "starts_at",
    "ends_at",
    "meeting_link",
    "venue",
    "max_participants",
    "apply_to_series",
];

/// PATCH `session/update/{id}/`.
///
/// # Errors
/// The gates, Django's 404 and refusals, DRF's field errors, or a failed write.
pub async fn update(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let s = lock_own(&mut tx, &id, me).await?;
    if ["COMPLETED", "CANCELLED", "REJECTED"].iter().any(|v| v.eq_ignore_ascii_case(&s.status)) {
        return Err(ApiError::bad(format!("Cannot edit a session that is {}.", s.status.to_lowercase())));
    }
    crate::form::strict(&body, UPDATE_KEYS)?;
    let series = body.truthy("apply_to_series").is_some();
    let mut e = Errors::default();
    let f = form::fields(&body, true, &mut e);
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    if f.starts_at.unwrap_or(s.starts_at) >= f.ends_at.unwrap_or(s.ends_at) {
        return Err(general(START_BEFORE_END));
    }
    let mode = f.mode.map_or(s.mode.clone(), str::to_owned);
    let venue = f.venue.clone().unwrap_or_else(|| s.venue.clone());
    let link = f.meeting_link.clone().unwrap_or_else(|| s.meeting_link.clone());
    let mut set: Vec<(&str, Arg)> = Vec::new();
    match mode.as_str() {
        "ONLINE" => set.push(("venue", Arg::Str(String::new()))),
        "OFFLINE" => set.push(("meeting_link", Arg::Str(String::new()))),
        _ => {
            if let Some(e) = form::mode_errors(Some(&mode), venue.as_deref(), link.as_deref()) {
                return Err(e.into_message_error());
            }
        }
    }
    put(&mut set, "title", f.title.clone().map(Arg::Str));
    put(&mut set, "description", f.description.clone().map(Arg::MaybeStr));
    put(&mut set, "mode", f.mode.map(|m| Arg::Str(m.into())));
    put(&mut set, "starts_at", f.starts_at.map(Arg::Time));
    put(&mut set, "ends_at", f.ends_at.map(Arg::Time));
    put(&mut set, "meeting_link", f.meeting_link.clone().map(Arg::MaybeStr));
    put(&mut set, "venue", f.venue.clone().map(Arg::MaybeStr));
    put(&mut set, "max_participants", f.max_participants.map(|n| Arg::MaybeStr(n.map(|n| n.to_string()))));
    let now = now_micros();
    write(&mut tx, "id = ?", vec![Arg::Str(s.id.clone())], &set, me, now).await?;
    let recurring = s.is_recurring == Some(true);
    let mut text = "Session updated successfully.".to_owned();
    if series && recurring {
        let shared: Vec<(&str, Arg)> = set.iter().filter(|(c, _)| SHARED.contains(c)).cloned().collect();
        let mut n = 0;
        if !shared.is_empty() {
            let root = s.parent_session_id.clone().unwrap_or_else(|| s.id.clone());
            let filter = "(id = ? OR parent_session_id = ?) AND status = 'SCHEDULED' AND is_deleted = 0 AND id <> ?";
            n = write(
                &mut tx,
                filter,
                vec![Arg::Str(root.clone()), Arg::Str(root), Arg::Str(s.id.clone())],
                &shared,
                me,
                now,
            )
            .await?;
        }
        text = format!("Session updated successfully. Propagated to {n} other session(s) in the series.");
    }
    let after: Own = sqlx::query_as(
        "SELECT id, title, description, mode, starts_at, ends_at, meeting_link, venue, max_participants, status, \
         is_recurring, parent_session_id FROM mentorship_session WHERE id = ?",
    )
    .bind(&s.id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let shown = |sent: Option<NaiveDateTime>, stored: NaiveDateTime| drf_datetime(sent.unwrap_or(stored));
    Ok(ok_with(
        &Message::general(text),
        &json!({
            "title": after.title,
            "description": after.description,
            "mode": after.mode,
            "starts_at": shown(f.starts_at, after.starts_at),
            "ends_at": shown(f.ends_at, after.ends_at),
            "meeting_link": after.meeting_link,
            "venue": after.venue,
            "max_participants": after.max_participants,
        }),
    ))
}

/// Adds `column = value` unless the column is already set or not sent.
fn put(set: &mut Vec<(&'static str, Arg)>, column: &'static str, value: Option<Arg>) {
    if let Some(v) = value
        && !set.iter().any(|(c, _)| *c == column)
    {
        set.push((column, v));
    }
}

/// Sets `set` and the updater on the sessions matching `filter`; how many
/// matched (counted under the lock, as Django's `update()` reports them).
async fn write(
    conn: &mut MySqlConnection,
    filter: &str,
    args: Vec<Arg>,
    set: &[(&str, Arg)],
    actor: &str,
    now: NaiveDateTime,
) -> sqlx::Result<u64> {
    let count = format!("SELECT COUNT(*) FROM mentorship_session WHERE {filter} FOR UPDATE");
    let n: i64 = platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(count)), args.clone())
        .fetch_one(&mut *conn)
        .await?;
    let columns: String = set.iter().fold(String::new(), |acc, (c, _)| acc + c + " = ?, ");
    let sql = format!("UPDATE mentorship_session SET {columns}updated_by = ?, updated_at = ? WHERE {filter}");
    let mut all: Vec<Arg> = set.iter().map(|(_, v)| v.clone()).collect();
    all.extend([Arg::Str(actor.to_owned()), Arg::Time(now)]);
    all.extend(args);
    execute(conn, sql, all).await?;
    Ok(u64::try_from(n).unwrap_or(0))
}

/// The notice to each participant of a deleted scheduled session.
pub fn cancelled_note<'a>(title: &str, starts_at: NaiveDate, actor: &'a str) -> (String, String, &'a str) {
    let description =
        format!("The session \"{title}\" on {} was cancelled by the mentor.", starts_at.format("%Y-%m-%d"));
    ("Session Cancelled".to_owned(), description, actor)
}

/// DELETE `session/update/{id}/`: a soft delete; a COMPLETED session stays,
/// and the participants of a SCHEDULED one are told.
///
/// # Errors
/// The gates, the 404, the refusal, or a failed write.
pub async fn delete(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let s = lock_own(&mut tx, &id, me).await?;
    if s.status.eq_ignore_ascii_case(COMPLETED) {
        return Err(ApiError::bad("A completed session cannot be deleted."));
    }
    sqlx::query("UPDATE mentorship_session SET is_deleted = 1, updated_at = ? WHERE id = ?")
        .bind(now_micros())
        .bind(&s.id)
        .execute(&mut *tx)
        .await?;
    let mut out = Outbox::new(&st.core);
    if s.status.eq_ignore_ascii_case(SCHEDULED) {
        let to: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM mentorship_session_user_link WHERE session_id = ? AND user_id <> ? ORDER BY 1",
        )
        .bind(&s.id)
        .bind(me)
        .fetch_all(&mut *tx)
        .await?;
        let (title, description, by) = cancelled_note(&s.title, s.starts_at.date(), me);
        let note = Note { title: &title, description: &description, button: None, url: None, created_by: by };
        notes::send(&mut out, &mut tx, &to, &note).await?;
    }
    out.commit(tx).await?;
    Ok(ok_message("Session deleted successfully."))
}

/// Whole minutes from `starts_at` to `ends_at`; none for an empty or
/// negative span (`chk_contrib_minutes`, W4-MEN-13).
///
/// ```
/// use chrono::NaiveDate;
/// let at = |m, s| NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(10, m, s).unwrap();
/// assert_eq!(mentors::sessions::edit::minutes(at(0, 0), at(45, 59)), Some(45));
/// assert_eq!(mentors::sessions::edit::minutes(at(0, 0), at(0, 59)), None);
/// assert_eq!(mentors::sessions::edit::minutes(at(5, 0), at(0, 0)), None);
/// ```
pub fn minutes(starts_at: NaiveDateTime, ends_at: NaiveDateTime) -> Option<i64> {
    Some((ends_at - starts_at).num_seconds().div_euclid(60)).filter(|m| *m > 0)
}

/// Marks session `id` COMPLETED by `actor` and its MENTOR rows ATTENDED with
/// the session's whole minutes: the manual route's write. The caller holds
/// the session row lock.
///
/// # Errors
/// A failed write.
pub async fn complete_session(
    conn: &mut MySqlConnection,
    id: &str,
    span: (NaiveDateTime, NaiveDateTime),
    actor: &str,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    complete_sessions(conn, &[(id, span)], Some(actor), now).await
}

/// [`complete_session`] for many sessions, in two statements whatever their
/// number: the status job's write too (Django's
/// `transition_mentorship_session_statuses`). With no `actor` each session
/// keeps its `updated_by`, as the job saved only `status` and `updated_at`.
/// The caller holds the session rows' locks.
///
/// # Errors
/// A failed write.
pub async fn complete_sessions(
    conn: &mut MySqlConnection,
    sessions: &[(&str, (NaiveDateTime, NaiveDateTime))],
    actor: Option<&str>,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    if sessions.is_empty() {
        return Ok(());
    }
    let ids = || sessions.iter().map(|(id, _)| Arg::Str((*id).to_owned()));
    let mut args = vec![Arg::MaybeStr(actor.map(str::to_owned)), Arg::Time(now)];
    args.extend(ids());
    let sql = format!(
        "UPDATE mentorship_session SET status = 'COMPLETED', updated_by = COALESCE(?, updated_by), updated_at = ? \
         WHERE id IN ({})",
        platform::sql::marks(sessions.len())
    );
    execute(&mut *conn, sql, args).await?;
    let mut args = Vec::with_capacity(sessions.len() * 3);
    for (id, (starts, ends)) in sessions {
        args.push(Arg::Str((*id).to_owned()));
        args.push(minutes(*starts, *ends).map_or(Arg::MaybeStr(None), Arg::Int));
    }
    args.extend(ids());
    let sql = format!(
        "UPDATE mentorship_session_user_link SET attendance_status = 'ATTENDED', contributed_minutes = CASE session_id \
         {} END WHERE participant_role = 'MENTOR' AND session_id IN ({})",
        vec!["WHEN ? THEN ?"; sessions.len()].join(" "),
        platform::sql::marks(sessions.len())
    );
    execute(conn, sql, args).await.map(drop)
}

/// POST `session/complete/{id}/`.
///
/// # Errors
/// The gates, the 404, Django's status refusal, the early refusal, or a
/// failed write.
pub async fn complete(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let s = lock_own(&mut tx, &id, me).await?;
    if !s.status.eq_ignore_ascii_case(SCHEDULED) {
        return Err(ApiError::bad(format!(
            "Only a scheduled session can be marked completed (current status: {}).",
            s.status
        )));
    }
    let now = now_micros();
    if now < s.starts_at {
        return Err(ApiError::bad("A session cannot be marked completed before it starts."));
    }
    complete_session(&mut tx, &s.id, (s.starts_at, s.ends_at), me, now).await?;
    tx.commit().await?;
    Ok(ok_message("Session marked as completed."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_is_set_once_and_only_when_sent() {
        let mut set = vec![("venue", Arg::Str(String::new()))];
        put(&mut set, "venue", Some(Arg::Str("Hall".into())));
        put(&mut set, "title", None);
        put(&mut set, "title", Some(Arg::Str("T".into())));
        assert_eq!(set, [("venue", Arg::Str(String::new())), ("title", Arg::Str("T".into()))]);
        let day = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let (t, d, by) = cancelled_note("Rust 101", day, "m");
        assert_eq!((t.as_str(), by), ("Session Cancelled", "m"));
        assert_eq!(d, "The session \"Rust 101\" on 2026-01-05 was cancelled by the mentor.");
    }
}
