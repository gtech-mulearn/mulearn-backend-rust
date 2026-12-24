//! The plumbing every ranked member list shares (the zonal, district and campus student lists, the campus
//! leaderboard): a page of rows with each row's rank, read in one more query ([`page`]), and an export that
//! streams every row by user id, ranked on a [`PeerBoard`] loaded once at the start ([`Rows`]).
//!
//! A list names two filters over `user u`: the rows it shows, and the members it ranks among
//! ([`super::ranks`]). The second is never the first's search, so searching never renumbers a page.

use std::marker::PhantomData;

use leaderboard::peers::{PeerBoard, WalletKey};
use platform::csv_export::Keyset;
use platform::paged::List;
use platform::pagination::Pagination;
use platform::sql::Where;
use sqlx::mysql::MySqlRow;
use sqlx::{FromRow, MySqlPool};

use super::ranks;

/// A member row of a list: who it is and how their wallet ranks.
pub trait Ranked: for<'r> FromRow<'r, MySqlRow> + Send + Unpin + 'static {
    /// The member's `user.id`.
    fn user_id(&self) -> &str;
    /// The member's wallet rank key; `None` without a wallet (no rank).
    fn wallet(&self) -> Option<WalletKey>;
}

/// Rows with their ranks, in order.
pub type RankedRows<T> = Vec<(T, Option<u64>)>;

/// One page of a ranked list.
#[derive(Debug)]
pub struct RankedPage<T> {
    /// The page's rows, each with its rank.
    pub rows: RankedRows<T>,
    /// `{count, totalPages, isNext, isPrev, nextPage}`.
    pub pagination: Pagination,
}

/// `rows` with the rank `ranks` holds for each; a row missing from `ranks` has none.
///
/// ```
/// use std::collections::HashMap;
/// use campus::scope::roster::with_ranks;
/// let ranks = HashMap::from([("a".to_owned(), 2)]);
/// let got = with_ranks(vec!["a", "b"], &ranks, |r| r);
/// assert_eq!(got, vec![("a", Some(2)), ("b", None)]);
/// ```
pub fn with_ranks<T, S: std::hash::BuildHasher>(
    rows: Vec<T>,
    ranks: &std::collections::HashMap<String, u64, S>,
    id: impl Fn(&T) -> &str,
) -> RankedRows<T> {
    rows.into_iter()
        .map(|row| {
            let rank = ranks.get(id(&row)).copied();
            (row, rank)
        })
        .collect()
}

/// The page of `list` that `raw` asks for, of the rows `filter` keeps, each ranked among the members `ranked`
/// keeps: the list's two queries, then one for the page's ranks.
///
/// # Errors
/// A failed query.
pub async fn page<T: Ranked>(
    pool: &MySqlPool,
    list: &List<'_>,
    raw: Option<&str>,
    filter: &Where,
    ranked: &Where,
) -> sqlx::Result<RankedPage<T>> {
    let page = list.fetch::<T>(pool, raw, &filter.sql(), filter.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(Ranked::user_id).collect();
    let ranks = ranks::of(pool, ranked, &ids).await?;
    Ok(RankedPage { rows: with_ranks(page.rows, &ranks, Ranked::user_id), pagination: page.pagination })
}

/// Every row of a `SELECT … FROM …` over `user u` that a filter keeps, by `u.id`, a page at a time
/// ([`Keyset`]), each ranked on the board loaded when the export started.
#[derive(Debug)]
pub struct Rows<T> {
    pool: MySqlPool,
    select: &'static str,
    keys: Keyset,
    board: PeerBoard,
    row: PhantomData<fn() -> T>,
}

impl<T: Ranked> Rows<T> {
    /// The rows of `select` that `filter` keeps, ranked among the members `ranked` keeps (their wallets are
    /// read now, in one query).
    ///
    /// # Errors
    /// A failed query.
    pub async fn new(pool: &MySqlPool, select: &'static str, filter: Where, ranked: &Where) -> sqlx::Result<Self> {
        let board = ranks::board(pool, ranked).await?;
        Ok(Self { pool: pool.clone(), select, keys: Keyset::new(filter, "u.id"), board, row: PhantomData })
    }

    /// The next page, each row with its rank, or `None` once every row was given.
    ///
    /// # Errors
    /// A failed query.
    pub async fn next(&mut self) -> sqlx::Result<Option<RankedRows<T>>> {
        let Some((w, tail)) = self.keys.page() else { return Ok(None) };
        let sql = format!("{} WHERE {}{tail}", self.select, w.sql());
        let rows: Vec<T> = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
            .fetch_all(&self.pool)
            .await?;
        self.keys.advance(rows.last().map(|r| r.user_id().to_owned()), rows.len());
        let board = &self.board;
        Ok(Some(
            rows.into_iter()
                .map(|row| {
                    let rank = row.wallet().map(|k| u64::from(board.rank(k)));
                    (row, rank)
                })
                .collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn a_row_without_a_rank_keeps_its_place() {
        let ranks = HashMap::from([("b".to_owned(), 1), ("c".to_owned(), 1)]);
        let got = with_ranks(vec![("a", 0), ("b", 1), ("c", 2)], &ranks, |r| r.0);
        assert_eq!(got, vec![(("a", 0), None), (("b", 1), Some(1)), (("c", 2), Some(1))]);
        assert_eq!(with_ranks(Vec::<&str>::new(), &ranks, |r| r), Vec::<(&str, Option<u64>)>::new());
    }
}
