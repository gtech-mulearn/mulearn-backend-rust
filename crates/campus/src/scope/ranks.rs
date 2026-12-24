//! Member ranks with [`leaderboard::peers`] semantics: a member's rank is 1 + the number of members whose
//! wallet is strictly ahead (more karma, or the same karma and a later `updated_at`, or both and an earlier
//! `created_at`), so wallets equal on all three share a rank.
//!
//! Django numbered the wallets of a whole zone or district with `ROW_NUMBER()` on every page view
//! (`utils.ranks_for_users`), so equal wallets swapped ranks between requests (W3-ZD-9), and it ranked
//! every wallet linked to the region, pending and suspended accounts included (W3-ZD-4). Here only members
//! ([`Scope::members`]) are ranked, and a member without a wallet has no rank (`null`, as in Django).
//!
//! A page asks for its rows' ranks in one query ([`of`]); an export, which ranks every row, loads every
//! member's wallet key once into a [`PeerBoard`] ([`board`]).

use std::collections::HashMap;

use chrono::NaiveDateTime;
use leaderboard::peers::{PeerBoard, WalletKey};
use platform::sql::fetch_in;
use sqlx::MySqlPool;

use super::Scope;

/// The members' wallets: `user u` joined to its one `wallet w`.
const WALLETS: &str = "FROM `user` u JOIN wallet w ON w.user_id = u.id";

/// The window's order: [`WalletKey`]'s, so `RANK()` counts exactly the wallets a [`PeerBoard`] puts ahead.
pub const ORDER: &str = "w.karma DESC, w.updated_at DESC, w.created_at ASC";

/// The query ranking the members of `scope` and keeping the ranks of the ids in the [`platform::sql::IDS`]
/// list: the filter is outside the window, so it does not change the numbering.
///
/// ```
/// use campus::scope::Scope;
/// use campus::scope::ranks::{ORDER, sql};
/// let q = sql(&Scope::Zone("z".into()));
/// assert!(q.starts_with(&format!("SELECT r.user_id, r.place FROM (SELECT w.user_id, RANK() OVER (ORDER BY {ORDER}) AS place FROM `user` u JOIN wallet w")));
/// assert!(q.ends_with(") r WHERE r.user_id IN ({ids})"));
/// ```
pub fn sql(scope: &Scope) -> String {
    format!(
        "SELECT r.user_id, r.place FROM (SELECT w.user_id, RANK() OVER (ORDER BY {ORDER}) AS place {WALLETS} \
         WHERE {}) r WHERE r.user_id IN ({})",
        scope.members().sql(),
        platform::sql::IDS
    )
}

/// The rank of each of `ids` that has a wallet, among the members of `scope`, in one query.
///
/// # Errors
/// A failed query.
pub async fn of(pool: &MySqlPool, scope: &Scope, ids: &[String]) -> sqlx::Result<HashMap<String, u64>> {
    let members = scope.members();
    let rows: Vec<(String, u64)> = fetch_in(pool, &sql(scope), members.args(), ids).await?;
    Ok(rows.into_iter().collect())
}

/// Every member's wallet key, sorted, for ranking every member of `scope` with [`PeerBoard::rank`].
///
/// # Errors
/// A failed query.
pub async fn board(pool: &MySqlPool, scope: &Scope) -> sqlx::Result<PeerBoard> {
    let members = scope.members();
    let sql = format!("SELECT w.karma, w.updated_at, w.created_at {WALLETS} WHERE {}", members.sql());
    let rows: Vec<(i64, NaiveDateTime, NaiveDateTime)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), members.args().iter().cloned())
            .fetch_all(pool)
            .await?;
    Ok(PeerBoard::new(
        rows.into_iter().map(|(karma, updated, created)| WalletKey::new(karma, updated, created)).collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_ranks_by_the_peer_board_key() {
        // WalletKey sorts by (Reverse(karma), Reverse(updated_at), created_at): the window must too.
        assert_eq!(ORDER, "w.karma DESC, w.updated_at DESC, w.created_at ASC");
        let q = sql(&Scope::Platform);
        assert!(q.contains("RANK() OVER"), "ties share a rank: {q}");
        assert!(q.contains(&Scope::Platform.members().sql()));
    }
}
