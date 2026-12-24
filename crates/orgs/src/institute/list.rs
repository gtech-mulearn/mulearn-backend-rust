//! `GET institutes/{org_type}/`, `GET institutes/{org_type}/{district_id}/`
//! (`InstitutionAPI`) and `GET institutes/{org_type}/csv/`
//! (`InstitutionCSVAPI`), rows as `InstitutionSerializer` shows them.
//!
//! - The lists are public, as on Django, paged, filtered by the path's type
//!   (compared in SQL, so `college` finds College) and district and by
//!   `zone_id`, `state_id`, `country_id` and `affiliation_id`, searched on
//!   title, code and the affiliation and location names, and sorted by
//!   Django's keys, then by id. Without a key: by karma, highest first, then
//!   by id (W3-ORG-17: Django's ties moved between pages). The count reads
//!   the joins only when a filter or the search needs them, and always
//!   counts the rows the page lists. A client may ask [`RATE`] times a
//!   minute (W3-ORG-24).
//! - The CSV is for Admins, every organisation of the type in id order,
//!   streamed (Django built it in memory, unbounded), named after the
//!   canonical type (W3-ORG-21: Django put the path text in the header). A
//!   type outside the four is [`BAD_TYPE`].

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::client_ip::ClientIp;
use platform::csv_export::{self, Keyset, Page, Pages};
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::throttle::{Limiter, Rate};
use serde_json::{Map, Value};
use sqlx::{FromRow, MySqlPool};

use super::located;
use crate::OrgsState;
use crate::kind::{BAD_TYPE, OrgType};

/// The keys of a row and the columns of the file, in order.
pub const HEADER: [&str; 10] =
    ["id", "title", "code", "affiliation", "district", "zone", "state", "country", "user_count", "total_karma"];

/// Requests a minute per client on the public lists.
pub const RATE: u32 = 600;

/// The public lists' limiter, its rate multiplied by `factor`
/// (`Settings::throttle_factor`).
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("public_organisations", Rate::per_minute(RATE).times(factor))
}

/// `InstitutionAPI`'s sort keys.
pub const SORT: SortMap = SortMap(&[
    ("title", &["o.title"]),
    ("code", &["o.code"]),
    ("affiliation", &["a.title"]),
    ("district", &["d.name"]),
    ("zone", &["z.name"]),
    ("state", &["s.name"]),
    ("country", &["c.name"]),
    ("karma", &["o.cached_total_karma"]),
    ("user_count", &["o.cached_member_count"]),
]);

/// The lists' SQL; the count's `FROM` is [`BARE`] unless a filter or the
/// search reads a joined table ([`filter`]).
pub const PUBLIC: List<'static> = List {
    count_from: located!(),
    select: concat!(
        "SELECT o.id, o.title, o.code, a.title AS affiliation, d.name AS district, z.name AS zone,
                s.name AS state, c.name AS country, o.cached_member_count AS user_count,
                o.cached_total_karma AS total_karma ",
        located!()
    ),
    sort: SORT,
    tiebreak: "o.id",
    default_order: "o.cached_total_karma DESC, o.id ASC",
};

/// The count's `FROM` when nothing reads a joined table: every join is a
/// `LEFT JOIN` on a key, so it adds no row and drops none.
pub const BARE: &str = "FROM organization o";

/// The columns the search box matches (Django's `search_fields`).
pub const SEARCHED: [&str; 7] = ["o.title", "o.code", "a.title", "d.name", "z.name", "s.name", "c.name"];

/// One organisation as the lists and the file show it.
#[derive(Debug, Clone, FromRow)]
pub struct Listed {
    id: String,
    title: String,
    code: String,
    affiliation: Option<String>,
    district: Option<String>,
    zone: Option<String>,
    state: Option<String>,
    country: Option<String>,
    user_count: i32,
    total_karma: i32,
}

impl Listed {
    /// The values in [`HEADER`] order.
    pub fn values(&self) -> [Value; 10] {
        [
            self.id.clone().into(),
            self.title.clone().into(),
            self.code.clone().into(),
            self.affiliation.clone().into(),
            self.district.clone().into(),
            self.zone.clone().into(),
            self.state.clone().into(),
            self.country.clone().into(),
            self.user_count.into(),
            self.total_karma.into(),
        ]
    }

    /// The JSON object, keys in [`HEADER`] order.
    pub fn json(&self) -> Value {
        let row: Map<String, Value> = HEADER.iter().map(|k| (*k).to_owned()).zip(self.values()).collect();
        Value::Object(row)
    }
}

/// The filter of a list request, and whether it reads a joined table.
///
/// ```
/// use orgs::institute::list::filter;
/// let (w, joined) = filter("college", None, Some("affiliation_id=a1&zone_id="));
/// assert_eq!((w.sql().as_str(), joined), ("o.org_type = ? AND o.affiliation_id = ?", false));
/// let (w, joined) = filter("college", Some("d1"), Some("state_id=s1&search=cet"));
/// assert!(w.sql().starts_with("o.org_type = ? AND o.district_id = ? AND z.state_id = ? AND (o.title LIKE ?"));
/// assert!(joined);
/// ```
pub fn filter(org_type: &str, district: Option<&str>, raw: Option<&str>) -> (Where, bool) {
    let mut w = Where::default();
    w.and("o.org_type = ?", [Arg::Str(org_type.to_owned())]);
    if let Some(district) = district {
        w.and("o.district_id = ?", [Arg::Str(district.to_owned())]);
    }
    let mut joined = false;
    for (key, column, reads_joins) in [
        ("zone_id", "d.zone_id", true),
        ("state_id", "z.state_id", true),
        ("country_id", "s.country_id", true),
        ("affiliation_id", "o.affiliation_id", false),
    ] {
        // Django's `if zone_id:`: an empty value filters nothing.
        if let Some(value) = query_last(raw, key).filter(|v| !v.is_empty()) {
            w.and(format!("{column} = ?"), [Arg::Str(value)]);
            joined |= reads_joins;
        }
    }
    let search = PageQuery::parse(raw).search;
    joined |= search.is_some();
    w.search(&SEARCHED, search.as_deref());
    (w, joined)
}

/// One page of a public list.
async fn listed(
    st: &OrgsState,
    ClientIp(ip): ClientIp,
    org_type: &str,
    district: Option<&str>,
    raw: Option<&str>,
) -> ApiResult<Response> {
    st.public.check(&ip.to_string())?;
    let (w, joined) = filter(org_type, district, raw);
    let list = List { count_from: if joined { PUBLIC.count_from } else { BARE }, ..PUBLIC };
    let page = list.fetch::<Listed>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Listed::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET institutes/{org_type}/`.
pub async fn public(
    State(st): State<OrgsState>,
    ip: ClientIp,
    Path(org_type): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    listed(&st, ip, &org_type, None, raw.as_deref()).await
}

/// `GET institutes/{org_type}/{district_id}/`.
pub async fn public_in_district(
    State(st): State<OrgsState>,
    ip: ClientIp,
    Path((org_type, district_id)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    listed(&st, ip, &org_type, Some(&district_id), raw.as_deref()).await
}

/// Every organisation of a type, by id, a page at a time.
struct Export {
    pool: MySqlPool,
    keys: Keyset,
}

impl Pages for Export {
    async fn next(&mut self) -> sqlx::Result<Option<Page>> {
        let Some((w, tail)) = self.keys.page() else { return Ok(None) };
        let sql = format!("{} WHERE {}{tail}", PUBLIC.select, w.sql());
        let rows: Vec<Listed> =
            platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
                .fetch_all(&self.pool)
                .await?;
        self.keys.advance(rows.last().map(|r| r.id.clone()), rows.len());
        Ok(Some(rows.iter().map(|r| r.values().iter().map(csv_export::cell).collect()).collect()))
    }
}

/// The file's name for `kind`.
///
/// ```
/// use orgs::kind::OrgType;
/// assert_eq!(orgs::institute::list::file_name(OrgType::College), "College data");
/// ```
pub fn file_name(kind: OrgType) -> String {
    format!("{} data", kind.as_str())
}

/// `GET institutes/{org_type}/csv/`.
pub async fn csv(State(st): State<OrgsState>, user: AuthUser, Path(org_type): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let kind = OrgType::parse(&org_type).ok_or_else(|| ApiError::bad(BAD_TYPE))?;
    let mut w = Where::default();
    w.and("o.org_type = ?", [Arg::Str(kind.as_str().to_owned())]);
    let pages = Export { pool: st.core.pool.clone(), keys: Keyset::new(w, "o.id") };
    Ok(csv_export::download(&file_name(kind), &HEADER, pages))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_in_the_serializers_keys() {
        let row = Listed {
            id: "o1".into(),
            title: "CET, Trivandrum".into(),
            code: "CET".into(),
            affiliation: Some("KTU".into()),
            district: None,
            zone: None,
            state: None,
            country: None,
            user_count: 3,
            total_karma: 40,
        };
        assert_eq!(
            row.json().to_string(),
            r#"{"id":"o1","title":"CET, Trivandrum","code":"CET","affiliation":"KTU","district":null,"zone":null,"state":null,"country":null,"user_count":3,"total_karma":40}"#
        );
        let cells: Vec<String> = row.values().iter().map(csv_export::cell).collect();
        assert_eq!(csv_export::line(&cells), "o1,\"CET, Trivandrum\",CET,KTU,,,,,3,40\r\n");
    }

    #[test]
    fn only_location_filters_and_the_search_read_the_joins() {
        assert!(!filter("x", Some("d"), None).1);
        assert!(!filter("x", None, Some("affiliation_id=a&pageIndex=2&sortBy=-zone")).1);
        for raw in ["zone_id=z", "state_id=s", "country_id=c", "search=k"] {
            assert!(filter("x", None, Some(raw)).1, "{raw}");
        }
        let (w, _) = filter("x", None, Some("zone_id=a&zone_id=b&country_id="));
        assert_eq!(w.args(), [Arg::Str("x".into()), Arg::Str("b".into())], "the last value; empty filters nothing");
        assert_eq!(PUBLIC.order(None), "o.cached_total_karma DESC, o.id ASC");
        assert_eq!(PUBLIC.order(Some("sortBy=-user_count")), "o.cached_member_count DESC, o.id ASC");
    }
}
