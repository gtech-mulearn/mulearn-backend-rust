//! Session and participant writes shared by the mentor's create, the
//! learner's request and the participant routes (Django
//! `MentorshipSession.objects.create`, `bulk_create` and
//! `MentorshipSessionUserLink.objects.create`).
//!
//! A series is two statements whatever its length: the sessions, then the
//! participant rows.

use chrono::NaiveDateTime;
use platform::sql::{Arg, execute, rows};
use sqlx::MySqlConnection;

use super::Kind;
use super::recur::Rule;

/// One session row to insert.
#[derive(Debug, Clone)]
pub struct Draft {
    /// Id.
    pub id: String,
    /// Kind.
    pub kind: Kind,
    /// The interest group or organisation.
    pub entity_id: Option<String>,
    /// Title.
    pub title: String,
    /// Description.
    pub description: Option<String>,
    /// Mode.
    pub mode: &'static str,
    /// Start.
    pub starts_at: NaiveDateTime,
    /// End.
    pub ends_at: NaiveDateTime,
    /// Meeting link.
    pub meeting_link: Option<String>,
    /// Venue.
    pub venue: Option<String>,
    /// Status.
    pub status: &'static str,
    /// Mentee cap.
    pub max_participants: Option<i64>,
    /// The series rule (`is_recurring` when set).
    pub rule: Option<Rule>,
    /// The series' first session.
    pub parent: Option<String>,
    /// Creator (and updater).
    pub created_by: String,
    /// Approved by the creator at creation.
    pub approved: bool,
    /// The learner who asked for it.
    pub requested_by: Option<String>,
}

impl Draft {
    /// The occurrence of this series starting at `starts_at`, keeping the
    /// length (`generate_recurring_sessions`).
    #[must_use]
    pub fn child(&self, starts_at: NaiveDateTime) -> Self {
        Self {
            id: new_id(),
            starts_at,
            ends_at: starts_at + (self.ends_at - self.starts_at),
            parent: Some(self.id.clone()),
            ..self.clone()
        }
    }

    fn args(&self, now: NaiveDateTime) -> Vec<Arg> {
        let approved = self.approved.then(|| self.created_by.clone());
        vec![
            Arg::Str(self.id.clone()),
            Arg::Str(self.kind.as_str().into()),
            Arg::MaybeStr(self.entity_id.clone()),
            Arg::Str(self.title.clone()),
            Arg::MaybeStr(self.description.clone()),
            Arg::Str(self.mode.into()),
            Arg::Time(self.starts_at),
            Arg::Time(self.ends_at),
            Arg::MaybeStr(self.meeting_link.clone()),
            Arg::MaybeStr(self.venue.clone()),
            Arg::Str(self.status.into()),
            Arg::MaybeStr(self.max_participants.map(|n| n.to_string())),
            Arg::Bool(self.rule.is_some()),
            Arg::MaybeStr(self.rule.map(|r| r.kind.to_owned())),
            Arg::MaybeStr(self.rule.map(|r| r.interval.to_string())),
            Arg::MaybeStr(self.rule.map(|r| r.end.format("%Y-%m-%d").to_string())),
            Arg::MaybeStr(self.parent.clone()),
            Arg::Str(self.created_by.clone()),
            Arg::Time(now),
            Arg::Str(self.created_by.clone()),
            Arg::Time(now),
            Arg::MaybeStr(approved.clone()),
            // `approved_at` is Django's `get_current_utc_time()`: whole seconds.
            Arg::MaybeStr(approved.map(|_| now.format("%Y-%m-%d %H:%M:%S").to_string())),
            Arg::MaybeStr(self.requested_by.clone()),
        ]
    }
}

/// A new row id (Django's `uuid.uuid4` default).
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The columns [`Draft`] fills, in order.
const COLUMNS: &str = "id, session_type, entity_id, title, description, mode, starts_at, ends_at, meeting_link, venue, \
     status, max_participants, is_recurring, recurrence_type, recurrence_interval, recurrence_end_date, \
     parent_session_id, created_by, created_at, updated_by, updated_at, approved_by, approved_at, requested_by";

/// The number of [`COLUMNS`].
const WIDTH: usize = 24;

/// Inserts `drafts` (none deleted) in one statement.
///
/// # Errors
/// A failed write.
pub async fn insert(conn: &mut MySqlConnection, drafts: &[Draft], now: NaiveDateTime) -> sqlx::Result<()> {
    if drafts.is_empty() {
        return Ok(());
    }
    let sql = format!("INSERT INTO mentorship_session ({COLUMNS}, is_deleted) VALUES {}", rows_with_flag(drafts.len()));
    execute(conn, sql, drafts.iter().flat_map(|d| d.args(now)).collect()).await?;
    Ok(())
}

/// `n` rows of [`WIDTH`] marks and a literal `is_deleted = 0`.
fn rows_with_flag(n: usize) -> String {
    rows(n, WIDTH).replace("?)", "?, 0)")
}

/// Adds `user_id` to each of `sessions` as `role` (INVITED), in one
/// statement; the new link ids, in order.
///
/// # Errors
/// A failed write.
pub async fn add_links(
    conn: &mut MySqlConnection,
    sessions: &[&str],
    user_id: &str,
    role: &str,
    now: NaiveDateTime,
) -> sqlx::Result<Vec<String>> {
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = sessions.iter().map(|_| new_id()).collect();
    let sql = format!(
        "INSERT INTO mentorship_session_user_link (id, session_id, user_id, participant_role, attendance_status, \
         created_at) VALUES {}",
        rows(sessions.len(), 6)
    );
    let args = ids
        .iter()
        .zip(sessions)
        .flat_map(|(id, s)| {
            [
                Arg::Str(id.clone()),
                Arg::Str((*s).to_owned()),
                Arg::Str(user_id.to_owned()),
                Arg::Str(role.to_owned()),
                Arg::Str("INVITED".into()),
                Arg::Time(now),
            ]
        })
        .collect();
    execute(conn, sql, args).await?;
    Ok(ids)
}

/// Locks the live session `id` until the transaction ends; its creator,
/// status, kind, entity, end and cap.
///
/// # Errors
/// A failed query.
pub async fn lock(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Locked>> {
    sqlx::query_as(
        "SELECT created_by, status, session_type, entity_id, ends_at, max_participants FROM mentorship_session \
         WHERE id = ? AND is_deleted = 0 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(conn)
    .await
}

/// What a write on one session reads under its lock.
#[derive(Debug, sqlx::FromRow)]
pub struct Locked {
    /// Creator.
    pub created_by: String,
    /// Status.
    pub status: String,
    /// Kind, as stored.
    pub session_type: String,
    /// Entity.
    pub entity_id: Option<String>,
    /// End.
    pub ends_at: NaiveDateTime,
    /// Mentee cap.
    pub max_participants: Option<i32>,
}

/// Whether the session's MENTEE seats are all taken (no cap: never).
///
/// # Errors
/// A failed query.
pub async fn full(conn: &mut MySqlConnection, id: &str, cap: Option<i32>) -> sqlx::Result<bool> {
    let Some(cap) = cap.filter(|c| *c != 0) else { return Ok(false) };
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM mentorship_session_user_link WHERE session_id = ? AND participant_role = 'MENTEE'",
    )
    .bind(id)
    .fetch_one(conn)
    .await?;
    Ok(n >= i64::from(cap))
}

/// Whether `user_id` already has a row on the session.
///
/// # Errors
/// A failed query.
pub async fn seated(conn: &mut MySqlConnection, id: &str, user_id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM mentorship_session_user_link WHERE session_id = ? AND user_id = ?)",
    )
    .bind(id)
    .bind(user_id)
    .fetch_one(conn)
    .await
}

/// Whether `user_id` has a `role` row on the session.
///
/// # Errors
/// A failed query.
pub async fn seated_as(conn: &mut MySqlConnection, id: &str, user_id: &str, role: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM mentorship_session_user_link WHERE session_id = ? AND user_id = ? \
         AND participant_role = ?)",
    )
    .bind(id)
    .bind(user_id)
    .bind(role)
    .fetch_one(conn)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_carry_the_flag_and_children_keep_the_length() {
        assert_eq!(rows_with_flag(1).matches('?').count(), WIDTH);
        assert!(rows_with_flag(2).ends_with("?, 0)") && rows_with_flag(2).matches(", 0)").count() == 2);
        assert_eq!(COLUMNS.split(", ").count(), WIDTH);
        let at = |h| chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(h, 0, 0).unwrap();
        let d = Draft {
            id: "p".into(),
            kind: Kind::Ig,
            entity_id: None,
            title: "t".into(),
            description: None,
            mode: "ONLINE",
            starts_at: at(9),
            ends_at: at(11),
            meeting_link: None,
            venue: None,
            status: "SCHEDULED",
            max_participants: None,
            rule: None,
            parent: None,
            created_by: "m".into(),
            approved: true,
            requested_by: None,
        };
        let c = d.child(at(13));
        assert_eq!((c.ends_at, c.parent.as_deref()), (at(15), Some("p")));
        assert_ne!(c.id, d.id);
        assert_eq!(d.args(at(1)).len(), WIDTH);
        assert_eq!(d.args(at(1))[21], Arg::MaybeStr(Some("m".into())));
    }
}
