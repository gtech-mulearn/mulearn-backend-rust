//! Rows in `intern_karma_activity_log`, the intern's Quest Log (Django
//! `utils/intern_karma.py` `award_intern_karma`). A row is written even for
//! 0 karma, so the event shows in the feed; the wallet and the notification
//! are touched only when karma is above 0, which part 1 never writes.

use chrono::NaiveDateTime;
use sqlx::MySqlConnection;

/// One Quest Log row.
#[derive(Debug, Clone, Copy)]
pub struct Activity<'a> {
    /// The intern.
    pub user_id: &'a str,
    /// The karma (0 here).
    pub karma: i64,
    /// `InternKarmaSource`.
    pub source: &'a str,
    /// The hashtag shown in the feed.
    pub hashtag: &'a str,
    /// Who gave it (`awarded_by`, `created_by`, `updated_by`).
    pub actor: &'a str,
    /// The team the event belongs to.
    pub team_id: Option<&'a str>,
    /// When.
    pub at: NaiveDateTime,
}

/// Writes `a` in the caller's transaction; returns the row's id.
///
/// # Errors
/// A failed insert.
pub async fn log(conn: &mut MySqlConnection, a: Activity<'_>) -> sqlx::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO intern_karma_activity_log (id, user_id, karma, task_id, hashtag, source, team_id, awarded_by, \
         created_by, created_at, updated_by, updated_at) VALUES (?, ?, ?, NULL, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(a.user_id)
    .bind(a.karma)
    .bind(a.hashtag)
    .bind(a.source)
    .bind(a.team_id)
    .bind(a.actor)
    .bind(a.actor)
    .bind(a.at)
    .bind(a.actor)
    .bind(a.at)
    .execute(conn)
    .await?;
    Ok(id)
}
