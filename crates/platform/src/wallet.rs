//! The karma column of `wallet`: the one writer every karma producer calls
//! (the wallet lines of Django `utils/karma.py` `add_karma` / `remove_karma`
//! and `utils/intern_karma.py` `change_wallet_karma`).
//!
//! [`add_karma`] adds a signed delta to the wallets of one or many users and
//! stamps `karma_last_updated_at` and `updated_at`, in the caller's
//! transaction. It takes no locks: each caller keeps its own lock order (the
//! users' rows first, in id order, where the caller locks them). A missing
//! wallet is created only when the caller asks ([`Missing::Create`]); the
//! karma logs stay in their own crates.

use sqlx::MySqlConnection;

use crate::sql::{expand_ids, repeat_row};
use crate::time::now_micros;

/// What [`add_karma`] does for a user without a wallet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing<'a> {
    /// Leaves the user without one: the delta reaches existing wallets only.
    Leave,
    /// Creates an empty wallet first, `created_by` and `updated_by` the
    /// given user.
    Create(&'a str),
}

/// The insert that creates the missing wallets of `n` users; a wallet that
/// exists is left as it is.
///
/// ```
/// assert_eq!(
///     platform::wallet::create_sql(2),
///     "INSERT INTO wallet (id, user_id, karma, coin, created_by, updated_by, created_at, updated_at) \
///      VALUES (?, ?, 0, 0, ?, ?, ?, ?), (?, ?, 0, 0, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE user_id = user_id"
/// );
/// ```
pub fn create_sql(n: usize) -> String {
    format!(
        "INSERT INTO wallet (id, user_id, karma, coin, created_by, updated_by, created_at, updated_at) VALUES {} \
         ON DUPLICATE KEY UPDATE user_id = user_id",
        repeat_row("(?, ?, 0, 0, ?, ?, ?, ?)", n)
    )
}

/// The update that adds the delta to the wallets of `n` users: binds the
/// delta, the time twice, then the user ids.
///
/// ```
/// assert_eq!(
///     platform::wallet::update_sql(2),
///     "UPDATE wallet SET karma = karma + ?, karma_last_updated_at = ?, updated_at = ? WHERE user_id IN (?, ?)"
/// );
/// ```
pub fn update_sql(n: usize) -> String {
    expand_ids(UPDATE, n)
}

const UPDATE: &str =
    "UPDATE wallet SET karma = karma + ?, karma_last_updated_at = ?, updated_at = ? WHERE user_id IN ({ids})";

/// Adds `karma` (negative takes it off) to the wallet of each of `users`,
/// in the caller's transaction, after creating the missing wallets when
/// `missing` asks. Every wallet changed gets the same
/// `karma_last_updated_at` and `updated_at`. Each user is named once by
/// the caller; no users, no query.
///
/// # Errors
/// A failed write.
pub async fn add_karma(
    conn: &mut MySqlConnection,
    users: &[impl AsRef<str>],
    karma: i64,
    missing: Missing<'_>,
) -> sqlx::Result<()> {
    if users.is_empty() {
        return Ok(());
    }
    let now = now_micros();
    if let Missing::Create(by) = missing {
        let q = users.iter().fold(sqlx::query(sqlx::AssertSqlSafe(create_sql(users.len()))), |q, u| {
            q.bind(uuid::Uuid::new_v4().to_string()).bind(u.as_ref().to_owned()).bind(by).bind(by).bind(now).bind(now)
        });
        q.execute(&mut *conn).await?;
    }
    let q = sqlx::query(sqlx::AssertSqlSafe(update_sql(users.len()))).bind(karma).bind(now).bind(now);
    users.iter().fold(q, |q, u| q.bind(u.as_ref().to_owned())).execute(conn).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_row_per_user_in_each_statement() {
        assert_eq!(create_sql(1).matches("(?, ?, 0, 0, ?, ?, ?, ?)").count(), 1);
        assert_eq!(create_sql(3).matches("(?, ?, 0, 0, ?, ?, ?, ?)").count(), 3);
        assert!(update_sql(1).ends_with("WHERE user_id IN (?)"));
        assert!(update_sql(3).ends_with("WHERE user_id IN (?, ?, ?)"));
    }

    #[test]
    fn an_existing_wallet_is_never_reset_by_the_create() {
        let sql = create_sql(1);
        assert!(sql.ends_with("ON DUPLICATE KEY UPDATE user_id = user_id"), "{sql}");
        assert!(!sql.contains("karma = "), "the create must not touch karma: {sql}");
    }

    #[test]
    fn the_delta_is_added_and_both_times_stamped() {
        let sql = update_sql(1);
        assert!(sql.contains("karma = karma + ?"), "{sql}");
        assert!(sql.contains("karma_last_updated_at = ?") && sql.contains("updated_at = ?"), "{sql}");
        assert_eq!(sql.matches('?').count(), 4, "delta, two times, one id: {sql}");
    }

    #[test]
    fn missing_says_who_creates() {
        assert_ne!(Missing::Leave, Missing::Create("u"));
        assert_eq!(Missing::Create("u"), Missing::Create("u"));
    }
}
