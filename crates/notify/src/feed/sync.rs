//! Receipts: a user's read and archive state for shared broadcasts.
//!
//! A receipt (`broadcast_notification_read`) is one row per broadcast and
//! user, kept unique by alter 1.99. Its `read_at` and `archived_at` are set
//! once and never moved.

use chrono::NaiveDateTime;
use platform::sql::{Arg, IDS, fetch_in, marks, query_in};
use sqlx::MySqlConnection;

use crate::audience::{VISIBLE, visible_args};

/// Which receipt timestamp a write sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// `read_at`.
    Read,
    /// `archived_at`.
    Archived,
}

impl Mark {
    /// The receipt column.
    pub fn column(self) -> &'static str {
        match self {
            Self::Read => "read_at",
            Self::Archived => "archived_at",
        }
    }
}

/// A new receipt id: Django's `uuid4().hex`.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Sets `mark` on the user's receipt for one broadcast, creating the
/// receipt when there is none (Django's `get_or_create`, then set the field
/// when it is empty).
pub async fn mark_one(
    conn: &mut MySqlConnection,
    user_id: &str,
    broadcast_id: &str,
    mark: Mark,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let col = mark.column();
    let sql = format!(
        "INSERT INTO broadcast_notification_read (id, broadcast_id, user_id, {col}) VALUES (?, ?, ?, ?) \
         ON DUPLICATE KEY UPDATE {col} = IFNULL({col}, ?)"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(new_id())
        .bind(broadcast_id)
        .bind(user_id)
        .bind(now)
        .bind(now)
        .execute(conn)
        .await?;
    Ok(())
}

/// Sets `mark` on the user's receipts for every broadcast they see, or only
/// those of `ids` (hex), and returns how many receipts changed (Django's
/// `_sync_broadcast_receipts`). Bounded by the number of live broadcasts,
/// never by audience size.
///
/// Missing receipts are inserted with the mark set; then every receipt
/// still without it is updated. A receipt a concurrent call inserted for
/// the other mark is caught by the update, so no write is lost.
pub async fn mark_all(
    conn: &mut MySqlConnection,
    user_id: &str,
    mark: Mark,
    now: NaiveDateTime,
    ids: Option<&[String]>,
) -> sqlx::Result<u64> {
    let col = mark.column();
    let mut before = vec![Arg::Str(user_id.to_owned())];
    before.extend(visible_args(user_id, now));
    let base = format!(
        "SELECT b.id, EXISTS (SELECT 1 FROM broadcast_notification_read r \
         WHERE r.broadcast_id = b.id AND r.user_id = ?) AS has_receipt \
         FROM broadcast_notification b WHERE {VISIBLE}"
    );
    let visible: Vec<(String, i64)> = match ids {
        Some(ids) => fetch_in(&mut *conn, &format!("{base} AND b.id IN ({IDS})"), &before, ids).await?,
        None => platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(base)), before).fetch_all(&mut *conn).await?,
    };
    if visible.is_empty() {
        return Ok(0);
    }
    let missing: Vec<&str> = visible.iter().filter(|(_, has)| *has == 0).map(|(id, _)| id.as_str()).collect();
    let mut inserted = 0;
    if !missing.is_empty() {
        let rows = vec![format!("({})", marks(4)); missing.len()].join(", ");
        let sql =
            format!("INSERT IGNORE INTO broadcast_notification_read (id, broadcast_id, user_id, {col}) VALUES {rows}");
        let q = missing.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, id| {
            q.bind(new_id()).bind(id.to_string()).bind(user_id.to_owned()).bind(now)
        });
        inserted = q.execute(&mut *conn).await?.rows_affected();
    }
    let ids: Vec<&str> = visible.iter().map(|(id, _)| id.as_str()).collect();
    let sql = format!(
        "UPDATE broadcast_notification_read SET {col} = ? WHERE user_id = ? AND {col} IS NULL AND broadcast_id IN ({IDS})"
    );
    let updated = query_in(&sql, &[Arg::Time(now), Arg::Str(user_id.to_owned())], &ids).execute(&mut *conn).await?;
    Ok(inserted + updated.rows_affected())
}
