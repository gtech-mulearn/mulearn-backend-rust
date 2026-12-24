//! `GET dashboard/roles/` and `GET dashboard/roles/csv/` (`RoleAPI.get`,
//! `RoleManagementCSV`).
//!
//! The list searches the id, title, description and both editors' names,
//! and sorts by Django's keys. `sortBy=members` orders by the verified count
//! the column shows, then id (W3-ROL-6: Django sorted by link id through a
//! join, repeating a role on a page). The counts of a page, and of each
//! export page, come from one grouped query (W3-ROL-14: Django's CSV ran
//! three queries per role).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::csv_export::{self, Keyset, Page, Pages};
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::Where;
use serde_json::Value;
use sqlx::MySqlPool;

use crate::RolesState;
use crate::row::{self, FROM, HEADER, Row, SELECT};

/// A role's verified links, for `sortBy=members`.
pub const MEMBERS: &str = "(SELECT COUNT(*) FROM user_role_link m WHERE m.role_id = r.id AND m.verified = 1)";

/// Django's search fields.
pub const SEARCH: [&str; 5] = ["r.id", "r.title", "r.description", "uu.full_name", "cu.full_name"];

/// The list: Django's sort map, primary key order by default.
pub const ROLES: List = List {
    count_from: FROM,
    select: SELECT,
    sort: SortMap(&[
        ("title", &["r.title"]),
        ("description", &["r.description"]),
        ("members", &[MEMBERS]),
        ("updated_by", &["uu.full_name"]),
        ("created_by", &["cu.full_name"]),
        ("updated_at", &["r.updated_at"]),
        ("created_at", &["r.created_at"]),
    ]),
    tiebreak: "r.id",
    default_order: "r.id ASC",
};

/// The member counts of `rows`, in order.
async fn counts(pool: &MySqlPool, rows: &[Row]) -> sqlx::Result<Vec<i64>> {
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let counts = row::members(pool, &ids).await?;
    Ok(rows.iter().map(|r| counts.get(&r.id).copied().unwrap_or(0)).collect())
}

/// `GET dashboard/roles/`.
pub async fn list(State(st): State<RolesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.search(&SEARCH, PageQuery::parse(raw).search.as_deref());
    let page = ROLES.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let counts = counts(&st.core.pool, &page.rows).await?;
    let data: Vec<Value> = page.rows.iter().zip(counts).map(|(r, n)| r.json(n)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// Every role, a page at a time in id order.
struct Export {
    pool: MySqlPool,
    keys: Keyset,
}

impl Pages for Export {
    async fn next(&mut self) -> sqlx::Result<Option<Page>> {
        let Some((w, tail)) = self.keys.page() else { return Ok(None) };
        let sql = format!("{SELECT} WHERE {}{tail}", w.sql());
        let rows: Vec<Row> = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
            .fetch_all(&self.pool)
            .await?;
        self.keys.advance(rows.last().map(|r| r.id.clone()), rows.len());
        let counts = counts(&self.pool, &rows).await?;
        Ok(Some(rows.iter().zip(counts).map(|(r, n)| r.cells(n)).collect()))
    }
}

/// `GET dashboard/roles/csv/`: `Roles.csv`.
pub async fn csv(State(st): State<RolesState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let pages = Export { pool: st.core.pool.clone(), keys: Keyset::new(Where::default(), "r.id") };
    Ok(csv_export::download("Roles", HEADER, pages))
}
