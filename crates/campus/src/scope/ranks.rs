//! Member ranks with [`leaderboard::peers`] semantics: a member's rank is 1 + the number of members whose
//! wallet is strictly ahead (more karma, or the same karma and a later `updated_at`, or both and an earlier
//! `created_at`), so wallets equal on all three share a rank.
//!
//! Django numbered the wallets of a whole zone, district or college with `ROW_NUMBER()` on every page view
//! (`utils.ranks_for_users`), so equal wallets swapped ranks between requests (W3-ZD-9), and it ranked
//! every wallet linked to the region, pending and suspended accounts included (W3-ZD-4). Here only members
//! are ranked: the users a filter over `user u` keeps, [`Scope::members`](super::Scope::members) narrowed
//! further when a page ranks within its filters (the campus student list does). A member without a wallet
//! has no rank (`null`, as in Django).
//!
//! A page asks for its rows' ranks in one query ([`of`]); an export, which ranks every row, loads every
//! member's wallet key once into a [`PeerBoard`] ([`board`]).

use std::collections::HashMap;

use chrono::NaiveDateTime;
use leaderboard::peers::{PeerBoard, WalletKey};
use platform::sql::{Where, fetch_in};
use sqlx::MySqlPool;

/// The members' wallets: `user u` joined to its one `wallet w`.
const WALLETS: &str = "FROM `user` u JOIN wallet w ON w.user_id = u.id";

/// The window's order: [`WalletKey`]'s, so `RANK()` counts exactly the wallets a [`PeerBoard`] puts ahead.
pub const ORDER: &str = "w.karma DESC, w.updated_at DESC, w.created_at ASC";

/// The query ranking the members `members` keeps (a filter over `user u`) and keeping the ranks of the ids
/// in the [`platform::sql::IDS`] list: the filter is outside the window, so it does not change the numbering.
///
/// ```
/// use campus::scope::Scope;
/// use campus::scope::ranks::{ORDER, sql};
/// let members = Scope::Zone("z".into()).members();
/// let q = sql(&members);
/// assert!(q.starts_with(&format!("SELECT r.user_id, r.place FROM (SELECT w.user_id, RANK() OVER (ORDER BY {ORDER}) AS place FROM `user` u JOIN wallet w")));
/// assert!(q.contains(&format!("WHERE {}) r", members.sql())));
/// assert!(q.ends_with(") r WHERE r.user_id IN ({ids})"));
/// ```
pub fn sql(members: &Where) -> String {
    format!(
        "SELECT r.user_id, r.place FROM (SELECT w.user_id, RANK() OVER (ORDER BY {ORDER}) AS place {WALLETS} \
         WHERE {}) r WHERE r.user_id IN ({})",
        members.sql(),
        platform::sql::IDS
    )
}

/// The rank of each of `ids` that has a wallet, among the members `members` keeps, in one query.
///
/// # Errors
/// A failed query.
pub async fn of(pool: &MySqlPool, members: &Where, ids: &[impl AsRef<str>]) -> sqlx::Result<HashMap<String, u64>> {
    let rows: Vec<(String, u64)> = fetch_in(pool, &sql(members), members.args(), ids).await?;
    Ok(rows.into_iter().collect())
}

/// Every wallet key of the members `members` keeps, sorted, for ranking each of them with
/// [`PeerBoard::rank`].
///
/// # Errors
/// A failed query.
pub async fn board(pool: &MySqlPool, members: &Where) -> sqlx::Result<PeerBoard> {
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
        let members = super::super::Scope::Platform.members();
        let q = sql(&members);
        assert!(q.contains("RANK() OVER"), "ties share a rank: {q}");
        assert!(q.contains(&members.sql()));
    }
}
