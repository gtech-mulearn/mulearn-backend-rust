//! Member karma per zone, district or college, ranked: the region rank of the zonal and district details
//! (`ZonalDetailsSerializer.get_rank`, `DistrictDetailsSerializer.get_rank`) and their top-3 charts
//! (`ZonalTopThreeDistrictAPI`, `DistrictTopThreeCampusAPI`).
//!
//! Django grouped by the region *and* each college's `created_at` and kept the last row per region, so a
//! region was ranked by one of its colleges (W3-ZD-3), and returned the top three in database order
//! (W3-ZD-7). Here a group's karma is the sum of its members' wallets, each member once ([`super::pairs`]);
//! groups rank by that sum, highest first, ties by name, then by id. Groups without a member are not
//! ranked.

use std::cmp::Ordering;

use platform::sql::Where;
use sqlx::{FromRow, MySqlPool};

use super::{Scope, pairs};

/// What karma is summed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    /// Zones.
    Zone,
    /// Districts.
    District,
    /// Colleges, named by their code.
    College,
}

impl Group {
    /// The member's group key (a column of `m`, `mo` or `md`), the group's table and its name column.
    ///
    /// ```
    /// use campus::scope::totals::Group;
    /// assert_eq!(Group::Zone.parts(), ("md.zone_id", "zone", "name"));
    /// assert_eq!(Group::District.parts(), ("mo.district_id", "district", "name"));
    /// assert_eq!(Group::College.parts(), ("mo.id", "organization", "code"));
    /// ```
    pub const fn parts(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Zone => ("md.zone_id", "zone", "name"),
            Self::District => ("mo.district_id", "district", "name"),
            Self::College => ("mo.id", "organization", "code"),
        }
    }

    /// The query summing member karma per group for the member links `links`.
    ///
    /// ```
    /// use campus::scope::Scope;
    /// use campus::scope::totals::Group;
    /// let sql = Group::College.sql(&Scope::District("d".into()).member_links());
    /// assert!(sql.starts_with("SELECT g.id, g.code AS name, CAST(COALESCE(SUM(w.karma), 0) AS SIGNED) AS karma FROM (SELECT DISTINCT mo.id AS gid"));
    /// assert!(sql.ends_with(") mem JOIN organization g ON g.id = mem.gid LEFT JOIN wallet w ON w.user_id = mem.uid GROUP BY g.id, g.code"));
    /// ```
    pub fn sql(self, links: &Where) -> String {
        let (key, table, name) = self.parts();
        format!(
            "SELECT g.id, g.{name} AS name, CAST(COALESCE(SUM(w.karma), 0) AS SIGNED) AS karma FROM ({}) mem \
             JOIN {table} g ON g.id = mem.gid LEFT JOIN wallet w ON w.user_id = mem.uid GROUP BY g.id, g.{name}",
            pairs(key, links)
        )
    }
}

/// One group's member karma.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Total {
    /// The group's id.
    pub id: String,
    /// Its name (a college's code).
    pub name: String,
    /// The sum of its members' karma; 0 when no member has a wallet.
    pub karma: i64,
}

/// The rank order: more karma first, then name, then id (a total order).
///
/// ```
/// use campus::scope::totals::{Total, order};
/// let t = |id: &str, name: &str, karma| Total { id: id.into(), name: name.into(), karma };
/// assert!(order(&t("b", "B", 9), &t("a", "A", 5)).is_lt());
/// assert!(order(&t("b", "A", 5), &t("a", "B", 5)).is_lt());
/// assert!(order(&t("a", "A", 5), &t("b", "A", 5)).is_lt());
/// ```
pub fn order(a: &Total, b: &Total) -> Ordering {
    b.karma.cmp(&a.karma).then_with(|| a.name.cmp(&b.name)).then_with(|| a.id.cmp(&b.id))
}

/// `totals` in rank [`order`].
pub fn ranked(mut totals: Vec<Total>) -> Vec<Total> {
    totals.sort_by(order);
    totals
}

/// The 1-based rank of group `id` in `ranked`; `None` when it is not there.
///
/// ```
/// use campus::scope::totals::{Total, position};
/// let t = |id: &str| Total { id: id.into(), name: id.into(), karma: 0 };
/// let ranked = [t("x"), t("y")];
/// assert_eq!((position(&ranked, "y"), position(&ranked, "z")), (Some(2), None));
/// ```
pub fn position(ranked: &[Total], id: &str) -> Option<u32> {
    ranked.iter().position(|t| t.id == id).map(|i| i as u32 + 1)
}

/// The member karma of every `group` with a member in `within`, ranked.
///
/// # Errors
/// A failed query.
pub async fn totals(pool: &MySqlPool, group: Group, within: &Scope) -> sqlx::Result<Vec<Total>> {
    let links = within.member_links();
    let rows =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(group.sql(&links))), links.args().iter().cloned())
            .fetch_all(pool)
            .await?;
    Ok(ranked(rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn t(id: &str, name: &str, karma: i64) -> Total {
        Total { id: id.into(), name: name.into(), karma }
    }

    #[test]
    fn karma_then_name_then_id() {
        let got = ranked(vec![t("1", "Beta", 5), t("2", "Alpha", 5), t("3", "Zeta", 9), t("0", "Alpha", 5)]);
        let ids: Vec<&str> = got.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["3", "0", "2", "1"]);
        assert_eq!(position(&got, "1"), Some(4));
    }

    proptest! {
        /// Whatever the input order, the ranking is the same and karma never rises down the list.
        #[test]
        fn the_ranking_is_a_total_order(rows in prop::collection::vec(("[a-c]{1,2}", "[A-C]{1,2}", 0i64..4), 0..12)) {
            let rows: Vec<Total> = rows.into_iter().map(|(id, name, karma)| t(&id, &name, karma)).collect();
            let mut reversed = rows.clone();
            reversed.reverse();
            let (a, b) = (ranked(rows), ranked(reversed));
            prop_assert_eq!(&a, &b);
            prop_assert!(a.windows(2).all(|w| w[0].karma >= w[1].karma));
        }
    }
}
