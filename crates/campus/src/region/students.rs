//! `GET student-details/` and `GET student-details/csv/`: Django's `ZonalStudentDetailsAPI`,
//! `ZonalStudentDetailsCSVAPI` and their district twins, with `ZonalStudentDetailsSerializer`.
//!
//! The region's members ([`Scope::members`]: suspended accounts and unverified links left out, W3-ZD-4) with
//! their karma, rank and level. Each member's rank is 1 + the members strictly ahead, so ties share it
//! ([`crate::scope::ranks`], W3-ZD-9). The list searches name and level name, sorts by `full_name`,
//! `muid`, `karma` or `level` (its order), always then by id; a missing or unknown `sortBy` keeps the default
//! order, the id (Django dropped every order then: W3-ZD-6). The file holds every member by id, ignores the
//! search and sort as Django did, is streamed page by page, is recorded first ([`users::export`],
//! W3-ZD-14) and counts against [`super::EXPORTS`] (W3-ZD-13).

use axum::response::Response;
use chrono::NaiveDateTime;
use leaderboard::peers::{PeerBoard, WalletKey};
use platform::auth::AuthUser;
use platform::csv_export::{self, Keyset, Page, Pages};
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::Where;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, MySqlPool};

use super::{Kind, home_of};
use crate::CampusState;
use crate::scope::{Scope, ranks};

/// The columns of a row and of the file, in order.
pub const HEADER: [&str; 5] = ["full_name", "muid", "karma", "rank", "level"];

/// The member's level, `ul` and `lv` (one row or none per user).
macro_rules! level_join {
    () => {
        "LEFT JOIN user_lvl_link ul ON ul.user_id = u.id LEFT JOIN level lv ON lv.id = ul.level_id"
    };
}

/// The list: Django's sort map plus the id tiebreak and default (W3-ZD-6).
pub const STUDENTS: List<'static> = List {
    count_from: "FROM `user` u",
    select: concat!(
        "SELECT u.id, u.full_name, u.muid, w.karma, w.updated_at AS wallet_updated, w.created_at AS wallet_created, ",
        "lv.name AS level FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id ",
        level_join!()
    ),
    sort: SortMap(&[
        ("full_name", &["u.full_name"]),
        ("muid", &["u.muid"]),
        ("karma", &["w.karma"]),
        ("level", &["lv.level_order"]),
    ]),
    tiebreak: "u.id",
    default_order: "u.id",
};

/// The count of a searched list, which reads the level name (wallet and level are one row or none per user,
/// so an unsearched count reads the users alone).
pub const SEARCHED: &str = concat!("FROM `user` u ", level_join!());

/// The `FROM` the list's count reads.
///
/// ```
/// use campus::region::students::{SEARCHED, STUDENTS, count_from};
/// assert_eq!((count_from(false), count_from(true)), (STUDENTS.count_from, SEARCHED));
/// ```
pub fn count_from(searched: bool) -> &'static str {
    if searched { SEARCHED } else { STUDENTS.count_from }
}

/// The members of `scope`, searched by name and level name.
///
/// ```
/// use campus::region::students::filter;
/// use campus::scope::Scope;
/// let scope = Scope::Zone("z".into());
/// assert_eq!(filter(&scope, None), scope.members());
/// let w = filter(&scope, Some("an"));
/// assert!(w.sql().ends_with(" AND (u.full_name LIKE ? OR lv.name LIKE ?)"));
/// ```
pub fn filter(scope: &Scope, search: Option<&str>) -> Where {
    let mut w = scope.members();
    w.search(&["u.full_name", "lv.name"], search);
    w
}

/// One member as the list and the file show them.
#[derive(Debug, Clone, FromRow)]
pub struct Student {
    id: String,
    full_name: String,
    muid: String,
    karma: Option<i64>,
    wallet_updated: Option<NaiveDateTime>,
    wallet_created: Option<NaiveDateTime>,
    level: Option<String>,
}

impl Student {
    /// The wallet's rank key; `None` without a wallet.
    pub fn key(&self) -> Option<WalletKey> {
        Some(WalletKey::new(self.karma?, self.wallet_updated?, self.wallet_created?))
    }

    /// The values in [`HEADER`] order, with the member's `rank`.
    pub fn values(&self, rank: Option<u64>) -> [Value; 5] {
        [json!(self.full_name), json!(self.muid), json!(self.karma), json!(rank), json!(self.level)]
    }

    /// The row as the list answers it.
    pub fn json(&self, rank: Option<u64>) -> Value {
        Value::Object(HEADER.iter().map(|k| (*k).to_owned()).zip(self.values(rank)).collect::<Map<_, _>>())
    }
}

/// `GET student-details/`: a page of members with their ranks (two queries for the page, one for its ranks).
pub async fn list(kind: Kind, st: &CampusState, user: &AuthUser, raw: Option<&str>) -> ApiResult<Response> {
    let home = home_of(st, user, kind).await?;
    let scope = kind.scope(&home);
    let search = PageQuery::parse(raw).search;
    let w = filter(&scope, search.as_deref());
    let list = List { count_from: count_from(search.is_some()), ..STUDENTS };
    let page = list.fetch::<Student>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let ids: Vec<String> = page.rows.iter().map(|r| r.id.clone()).collect();
    let ranks = ranks::of(&st.core.pool, &scope, &ids).await?;
    let data: Vec<Value> = page.rows.iter().map(|r| r.json(ranks.get(&r.id).copied())).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// Every member, by id, a page at a time, ranked on the board loaded at the start.
struct Export {
    pool: MySqlPool,
    keys: Keyset,
    board: PeerBoard,
}

impl Pages for Export {
    async fn next(&mut self) -> sqlx::Result<Option<Page>> {
        let Some((w, tail)) = self.keys.page() else { return Ok(None) };
        let sql = format!("{} WHERE {}{tail}", STUDENTS.select, w.sql());
        let rows: Vec<Student> =
            platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
                .fetch_all(&self.pool)
                .await?;
        self.keys.advance(rows.last().map(|r| r.id.clone()), rows.len());
        let board = &self.board;
        let cells = |r: &Student| {
            let rank = r.key().map(|k| u64::from(board.rank(k)));
            r.values(rank).iter().map(csv_export::cell).collect()
        };
        Ok(Some(rows.iter().map(cells).collect()))
    }
}

/// `GET student-details/csv/`: every member as "Zonal Student Details.csv" or "District Student
/// Details.csv".
pub async fn csv(kind: Kind, st: &CampusState, user: &AuthUser) -> ApiResult<Response> {
    let home = home_of(st, user, kind).await?;
    st.exports.check(user.id())?;
    let scope = kind.scope(&home);
    let w = scope.members();
    let route = kind.route("student-details/csv/");
    let detail = json!({ kind.region_key(): kind.region_id(&home) });
    users::export::record(&st.core.pool, user.id(), ("user", &route), STUDENTS.count_from, &w, detail).await?;
    let board = ranks::board(&st.core.pool, &scope).await?;
    let pages = Export { pool: st.core.pool.clone(), keys: Keyset::new(w, "u.id"), board };
    Ok(csv_export::download(kind.students_file(), &HEADER, pages))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn t(d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, d).unwrap().and_hms_opt(0, 0, 0).unwrap()
    }

    fn student(karma: Option<i64>) -> Student {
        Student {
            id: "u".into(),
            full_name: "Asha, K".into(),
            muid: "asha@mulearn".into(),
            karma,
            wallet_updated: karma.map(|_| t(2)),
            wallet_created: karma.map(|_| t(1)),
            level: None,
        }
    }

    #[test]
    fn a_row_in_djangos_keys_and_order() {
        let s = student(Some(40));
        assert_eq!(
            s.json(Some(3)).to_string(),
            r#"{"full_name":"Asha, K","muid":"asha@mulearn","karma":40,"rank":3,"level":null}"#
        );
        assert_eq!(s.key(), Some(WalletKey::new(40, t(2), t(1))));
        let cells: Vec<String> = s.values(Some(3)).iter().map(csv_export::cell).collect();
        assert_eq!(csv_export::line(&cells), "\"Asha, K\",asha@mulearn,40,3,\r\n");
    }

    #[test]
    fn no_wallet_no_karma_no_rank() {
        let s = student(None);
        assert_eq!(s.key(), None);
        assert_eq!(s.json(None)["karma"], Value::Null);
        assert_eq!(s.json(None)["rank"], Value::Null);
    }

    #[test]
    fn the_sort_map_is_djangos_with_an_id_tiebreak() {
        assert_eq!(STUDENTS.order(Some("sortBy=-karma")), "w.karma DESC, u.id ASC");
        assert_eq!(STUDENTS.order(Some("sortBy=level")), "lv.level_order ASC, u.id ASC");
        assert_eq!(STUDENTS.order(Some("sortBy=muid")), "u.muid ASC, u.id ASC");
        assert_eq!(STUDENTS.order(Some("sortBy=full_name")), "u.full_name ASC, u.id ASC");
        assert_eq!(STUDENTS.order(Some("sortBy=rank")), "u.id", "an unknown key keeps the default (W3-ZD-6)");
        assert_eq!(STUDENTS.order(None), "u.id");
    }
}
