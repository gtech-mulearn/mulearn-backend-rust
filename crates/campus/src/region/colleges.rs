//! `GET college-details/` and `GET college-details/csv/`: Django's `ZonalCollegeDetailsAPI`,
//! `ZonalCollegeDetailsCSVAPI` and their district twins (`DistrictsCollageDetails*`), with
//! `ZonalCollegeDetailsSerializer`.
//!
//! The region's colleges ([`Scope::colleges`]) with their level (`college.level`, sent as text, as Django's
//! `CharField` did) and lead. The list searches title and code and sorts by `title`, `code` or `level`
//! (`level` is new: the dashboard sends it), always then by id; without a known `sortBy` the order is the
//! id (Django gave no order at all: W3-ZD-6).
//!
//! A college's lead is a member of it ([`Scope::member_links`]) holding a verified, active Campus Lead
//! link, the oldest link first, then by name (Django took the first of any Campus Lead link, pending or
//! revoked: W3-ZD-5). Leads are read for the page's colleges only, in one query, never for the whole
//! region per row. The file streams every college by id, is recorded first ([`users::export`], W3-ZD-14)
//! and counts against [`super::EXPORTS`] (W3-ZD-13).

use std::collections::HashMap;

use axum::response::Response;
use platform::auth::AuthUser;
use platform::csv_export::{self, Keyset, Page, Pages};
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::role;
use platform::sql::{Arg, Where, marks};
use serde_json::{Map, Value, json};
use sqlx::{FromRow, MySqlPool};

use super::{Kind, home_of};
use crate::CampusState;
use crate::scope::{MEMBER_LINKS, Scope, colleges_from};

/// The columns of a row and of the file, in order.
pub const HEADER: [&str; 5] = ["id", "title", "code", "level", "lead"];

/// The list: Django's search and sort map, plus `level`, the id tiebreak and default (W3-ZD-6).
pub const COLLEGES: List<'static> = List {
    count_from: concat!("FROM ", colleges_from!()),
    select: concat!(
        "SELECT mo.id, mo.title, mo.code, c.level FROM ",
        colleges_from!(),
        " LEFT JOIN college c ON c.org_id = mo.id"
    ),
    sort: SortMap(&[("title", &["mo.title"]), ("code", &["mo.code"]), ("level", &["c.level"])]),
    tiebreak: "mo.id",
    default_order: "mo.id",
};

/// One college as the list and the file show it.
#[derive(Debug, Clone, FromRow)]
pub struct College {
    id: String,
    title: String,
    code: String,
    level: Option<i32>,
}

impl College {
    /// The values in [`HEADER`] order, with the college's lead.
    pub fn values(&self, lead: Option<&String>) -> [Value; 5] {
        [json!(self.id), json!(self.title), json!(self.code), json!(self.level.map(|l| l.to_string())), json!(lead)]
    }

    /// The row as the list answers it.
    pub fn json(&self, lead: Option<&String>) -> Value {
        Value::Object(HEADER.iter().map(|k| (*k).to_owned()).zip(self.values(lead)).collect::<Map<_, _>>())
    }
}

/// The query for the leads of the colleges in the [`platform::sql::IDS`] list, best first per college.
///
/// ```
/// use campus::region::colleges::leads_sql;
/// use campus::scope::Scope;
/// let (sql, args) = leads_sql(&Scope::Zone("z".into()), 2);
/// assert!(sql.contains("AND mo.id IN (?, ?)"));
/// assert!(sql.ends_with("ORDER BY mo.id, rl.created_at, u.full_name, rl.id"));
/// assert_eq!(args.len(), 2, "the zone and the role title; the ids are bound after");
/// ```
pub fn leads_sql(scope: &Scope, n: usize) -> (String, Vec<Arg>) {
    let mut w = scope.member_links();
    w.and("r.title = ?", [Arg::Str(role::CAMPUS_LEAD.to_owned())]).and(platform::held_link!("rl"), []);
    let sql = format!(
        "SELECT mo.id, u.full_name FROM {MEMBER_LINKS} JOIN user_role_link rl ON rl.user_id = u.id \
         JOIN role r ON r.id = rl.role_id WHERE {} AND mo.id IN ({}) ORDER BY mo.id, rl.created_at, u.full_name, rl.id",
        w.sql(),
        marks(n)
    );
    (sql, w.args().to_vec())
}

/// The first of `rows` (college id, lead name) for each college.
///
/// ```
/// use campus::region::colleges::first_per_college;
/// let rows = vec![("a".to_owned(), "Old".to_owned()), ("a".to_owned(), "New".to_owned()), ("b".to_owned(), "B".to_owned())];
/// let leads = first_per_college(rows);
/// assert_eq!((leads["a"].as_str(), leads["b"].as_str(), leads.len()), ("Old", "B", 2));
/// ```
pub fn first_per_college(rows: Vec<(String, String)>) -> HashMap<String, String> {
    let mut leads = HashMap::new();
    for (college, name) in rows {
        leads.entry(college).or_insert(name);
    }
    leads
}

/// The lead of each of `colleges` that has one, in one query (none for an empty list).
///
/// # Errors
/// A failed query.
pub async fn leads(pool: &MySqlPool, scope: &Scope, colleges: &[College]) -> sqlx::Result<HashMap<String, String>> {
    if colleges.is_empty() {
        return Ok(HashMap::new());
    }
    let (sql, args) = leads_sql(scope, colleges.len());
    let q = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args);
    let rows = colleges.iter().fold(q, |q, c| q.bind(c.id.clone())).fetch_all(pool).await?;
    Ok(first_per_college(rows))
}

/// The colleges of `scope`, searched by title and code.
///
/// ```
/// use campus::region::colleges::filter;
/// use campus::scope::Scope;
/// let scope = Scope::District("d".into());
/// assert_eq!(filter(&scope, None), scope.colleges());
/// assert!(filter(&scope, Some("x")).sql().ends_with(" AND (mo.title LIKE ? OR mo.code LIKE ?)"));
/// ```
pub fn filter(scope: &Scope, search: Option<&str>) -> Where {
    let mut w = scope.colleges();
    w.search(&["mo.title", "mo.code"], search);
    w
}

/// `GET college-details/`: a page of colleges with their leads (three queries).
pub async fn list(kind: Kind, st: &CampusState, user: &AuthUser, raw: Option<&str>) -> ApiResult<Response> {
    let home = home_of(st, user, kind).await?;
    let scope = kind.scope(&home);
    let w = filter(&scope, PageQuery::parse(raw).search.as_deref());
    let page = COLLEGES.fetch::<College>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let leads = leads(&st.core.pool, &scope, &page.rows).await?;
    let data: Vec<Value> = page.rows.iter().map(|c| c.json(leads.get(&c.id))).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// Every college, by id, a page at a time, each page with its leads.
struct Export {
    pool: MySqlPool,
    scope: Scope,
    keys: Keyset,
}

impl Pages for Export {
    async fn next(&mut self) -> sqlx::Result<Option<Page>> {
        let Some((w, tail)) = self.keys.page() else { return Ok(None) };
        let sql = format!("{} WHERE {}{tail}", COLLEGES.select, w.sql());
        let rows: Vec<College> =
            platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
                .fetch_all(&self.pool)
                .await?;
        self.keys.advance(rows.last().map(|r| r.id.clone()), rows.len());
        let leads = leads(&self.pool, &self.scope, &rows).await?;
        Ok(Some(rows.iter().map(|c| c.values(leads.get(&c.id)).iter().map(csv_export::cell).collect()).collect()))
    }
}

/// `GET college-details/csv/`: every college as "Zonal College Details.csv" or "District College
/// Details.csv".
pub async fn csv(kind: Kind, st: &CampusState, user: &AuthUser) -> ApiResult<Response> {
    let home = home_of(st, user, kind).await?;
    st.exports.check(user.id())?;
    let scope = kind.scope(&home);
    let w = scope.colleges();
    let route = kind.route("college-details/csv/");
    let detail = json!({ kind.region_key(): kind.region_id(&home) });
    users::export::record(&st.core.pool, user.id(), ("organization", &route), COLLEGES.count_from, &w, detail).await?;
    let pages = Export { pool: st.core.pool.clone(), scope, keys: Keyset::new(w, "mo.id") };
    Ok(csv_export::download(kind.colleges_file(), &HEADER, pages))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_in_djangos_keys_with_the_level_as_text() {
        let c = College { id: "o".into(), title: "CET".into(), code: "CET1".into(), level: Some(3) };
        let lead = "Asha".to_owned();
        assert_eq!(
            c.json(Some(&lead)).to_string(),
            r#"{"id":"o","title":"CET","code":"CET1","level":"3","lead":"Asha"}"#
        );
        let none = College { level: None, ..c };
        assert_eq!(none.json(None).to_string(), r#"{"id":"o","title":"CET","code":"CET1","level":null,"lead":null}"#);
        let cells: Vec<String> = none.values(None).iter().map(csv_export::cell).collect();
        assert_eq!(csv_export::line(&cells), "o,CET,CET1,,\r\n");
    }

    #[test]
    fn the_sort_map_adds_level_and_an_id_tiebreak() {
        assert_eq!(COLLEGES.order(Some("sortBy=-code")), "mo.code DESC, mo.id ASC");
        assert_eq!(COLLEGES.order(Some("sortBy=level")), "c.level ASC, mo.id ASC");
        assert_eq!(COLLEGES.order(Some("sortBy=title")), "mo.title ASC, mo.id ASC");
        assert_eq!(COLLEGES.order(Some("sortBy=lead")), "mo.id", "an unknown key keeps the default");
        assert_eq!(COLLEGES.order(None), "mo.id");
    }
}
