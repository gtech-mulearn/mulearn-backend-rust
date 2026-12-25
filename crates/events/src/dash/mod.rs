//! The dashboard events module, `api/v1/dashboard/events/`
//! (`api/dashboard/events/`). The route table is in the crate root; the
//! event tasks (`manage/{id}/tasks/…`) and `tasks/` are served by the
//! `tasks` crate, which reads [`access`] and [`visibility`](crate::visibility).
//!
//! Every dashboard read applies the one visibility rule (ADR 0030) or is a
//! manager's or reviewer's view: an event the caller may not
//! see answers "Event not found.", as a missing one does.

pub mod access;
pub mod analytics;
pub mod browse;
pub mod calendar;
pub mod collab;
pub mod form;
pub mod history;
pub mod images;
pub mod invitable;
pub mod invites;
pub mod manage;
pub mod meta;
pub mod notice;
pub mod organizer;
pub mod owners;
pub mod people;
pub mod review;
pub mod scoped;
pub mod status;
pub mod view;

use chrono::NaiveDateTime;
use platform::envelope::ApiError;
use platform::sql::{Arg, Where};
use sqlx::MySqlConnection;

use crate::detail::DetailRow;
use crate::rows::{EventRow, FROM, SELECT};
use crate::visibility::{self, Viewer};

/// The refusal for a missing or hidden event.
pub const NOT_FOUND: &str = "Event not found.";

/// The route prefix.
pub const BASE: &str = "/api/v1/dashboard/events";

/// The 400 for a missing or hidden event.
pub fn not_found() -> ApiError {
    ApiError::bad(NOT_FOUND)
}

/// Loads one event (`live`: not deleted, `get_live_events`), locking its
/// row when `lock` (inside a transaction).
///
/// # Errors
/// A failed query.
pub async fn load(conn: &mut MySqlConnection, id: &str, live: bool, lock: bool) -> sqlx::Result<Option<EventRow>> {
    let sql = format!(
        "{SELECT} {FROM} WHERE e.id = ?{}{}",
        if live { " AND e.deleted_at IS NULL" } else { "" },
        if lock { " FOR UPDATE OF e" } else { "" }
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await
}

/// Loads one event with its scope targets, for the detail.
///
/// # Errors
/// A failed query.
pub async fn load_detail(conn: &mut MySqlConnection, id: &str, live: bool) -> sqlx::Result<Option<DetailRow>> {
    let sql = format!(
        "{SELECT}, sorg.title AS scope_org_title, sorg.org_type AS scope_org_type, sig.name AS scope_ig_name
         {FROM}
         LEFT JOIN organization sorg ON sorg.id = e.scope_org_id
         LEFT JOIN interest_group sig ON sig.id = e.scope_ig_id
         WHERE e.id = ?{}",
        if live { " AND e.deleted_at IS NULL" } else { "" }
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await
}

/// Whether the viewer may see the event under the visibility rule.
///
/// # Errors
/// A failed query.
pub async fn visible(conn: &mut MySqlConnection, viewer: &Viewer, id: &str) -> sqlx::Result<bool> {
    let mut w = Where::default();
    w.and("e.id = ?", [Arg::Str(id.to_owned())]);
    visibility::condition(viewer, &mut w);
    let sql = format!("SELECT EXISTS (SELECT 1 FROM events e WHERE {})", w.sql());
    platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), w.args()).fetch_one(conn).await
}

/// The dedupe occurrence of a notification about an event changed at
/// `at`: `f"{event.id}:{event.updated_at.isoformat()}"`.
///
/// ```
/// let at = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_micro_opt(10, 0, 0, 120).unwrap();
/// assert_eq!(events::dash::occurrence("e1", at), "e1:2026-01-05T10:00:00.000120+00:00");
/// ```
pub fn occurrence(id: &str, at: NaiveDateTime) -> String {
    format!("{id}:{}", platform::time::py_isoformat_utc(at))
}

/// The ids of the listed events the user marked interest in.
///
/// # Errors
/// A failed query.
pub async fn interested_in(
    pool: &sqlx::MySqlPool,
    user_id: &str,
    ids: &[&str],
) -> sqlx::Result<std::collections::HashSet<String>> {
    let rows: Vec<(String,)> = platform::sql::fetch_in(
        pool,
        "SELECT event_id FROM events_interest WHERE user_id = ? AND event_id IN ({ids})",
        &[Arg::Str(user_id.to_owned())],
        ids,
    )
    .await?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}
