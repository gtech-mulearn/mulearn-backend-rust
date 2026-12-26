//! Rows in `system_action_log`, the audit trail Django's task, announcement
//! and push pages write (`utils/task_verification.py:log_task_action`,
//! `api/notification/audit.py:record`).
//!
//! A row is written inside the caller's transaction, so the change and its
//! audit row commit or roll back together, as in Django. Which db-scripts
//! alter adds each `action_type` value is listed with [`Action`].

use chrono::NaiveDateTime;
use serde_json::Value;
use sqlx::mysql::MySqlArguments;
use sqlx::query::Query;
use sqlx::{MySql, MySqlConnection};

/// `system_action_log.remarks` is `VARCHAR(500)`; Django slices to 500 characters.
pub const REMARKS_MAX: usize = 500;

#[path = "audit_action.rs"]
mod action;
pub use action::Action;

/// One audit row. `entity_name` names the table the row is about
/// (`task_list`, `broadcast_notification`, ...), `entity_id` its id.
#[derive(Debug)]
pub struct Entry<'a> {
    /// What happened.
    pub action: Action,
    /// Who did it.
    pub actor_id: &'a str,
    /// The user it was done to, if any.
    pub subject_id: Option<&'a str>,
    /// The interest group it concerns, if any.
    pub ig_id: Option<&'a str>,
    /// The table the row is about.
    pub entity_name: &'a str,
    /// That row's id.
    pub entity_id: &'a str,
    /// The state before, as JSON.
    pub old_data: Option<Value>,
    /// The state after, as JSON.
    pub new_data: Option<Value>,
    /// Free text, cut to [`REMARKS_MAX`] characters.
    pub remarks: Option<String>,
}

/// The insert of [`record`] and [`record_many`], before its `VALUES` rows.
const INSERT: &str = "INSERT INTO system_action_log (id, action_type, actor_user_id, subject_user_id, ig_id, \
                      entity_name, entity_id, old_data, new_data, remarks, created_at) VALUES ";

/// One `VALUES` row of [`INSERT`].
const ROW: &str = "(?, ?, ?, ?, ?, ?, ?, CAST(? AS JSON), CAST(? AS JSON), ?, ?)";

/// Rows per statement of [`record_many`]: 11 values a row, far below
/// MySQL's 65,535 placeholders.
pub const MANY_ROWS: usize = 500;

/// Binds one [`ROW`]: `entry` as row `id`, written at `at`.
fn bind<'q>(
    q: Query<'q, MySql, MySqlArguments>,
    id: String,
    entry: &Entry<'_>,
    at: NaiveDateTime,
) -> Query<'q, MySql, MySqlArguments> {
    q.bind(id)
        .bind(entry.action.as_str())
        .bind(entry.actor_id.to_owned())
        .bind(entry.subject_id.map(str::to_owned))
        .bind(entry.ig_id.map(str::to_owned))
        .bind(entry.entity_name.to_owned())
        .bind(entry.entity_id.to_owned())
        .bind(entry.old_data.as_ref().map(Value::to_string))
        .bind(entry.new_data.as_ref().map(Value::to_string))
        .bind(entry.remarks.as_deref().map(|r| clip_remarks(r).to_owned()))
        .bind(at)
}

/// Writes `entry` and returns the new row's id (a hyphenated UUID, as
/// Django's `default=uuid.uuid4` stores it).
pub async fn record(conn: &mut MySqlConnection, entry: Entry<'_>) -> sqlx::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let sql = format!("{INSERT}{ROW}");
    bind(sqlx::query(sqlx::AssertSqlSafe(sql)), id.clone(), &entry, crate::time::now_micros()).execute(conn).await?;
    Ok(id)
}

/// Writes every entry, one multi-row insert per [`MANY_ROWS`], so a change
/// to many rows audits each of them without a query per row. Nothing for
/// no entries.
///
/// # Errors
/// A failed insert.
pub async fn record_many(conn: &mut MySqlConnection, entries: Vec<Entry<'_>>) -> sqlx::Result<()> {
    let at = crate::time::now_micros();
    for chunk in entries.chunks(MANY_ROWS) {
        let sql = format!("{INSERT}{}", crate::sql::repeat_row(ROW, chunk.len()));
        let q = chunk.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, entry| {
            bind(q, uuid::Uuid::new_v4().to_string(), entry, at)
        });
        q.execute(&mut *conn).await?;
    }
    Ok(())
}

/// Python `remarks[:500]`: at most [`REMARKS_MAX`] characters, never a byte cut.
pub fn clip_remarks(text: &str) -> &str {
    match text.char_indices().nth(REMARKS_MAX) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;
