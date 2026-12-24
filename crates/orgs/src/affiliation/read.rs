//! The three affiliation lists.
//!
//! - `GET dashboard/affiliation/` (`AffiliationCRUDAPI.get`): paged
//!   `{id, title, organization_count, created_by, updated_by, updated_at,
//!   created_at}` (editors by full name), searched and sorted by title. For
//!   Admins only (W3-ROL-16: Django served it to every logged-in user). The
//!   counts of a page come from one grouped query.
//! - `GET dashboard/organisation/institutes/org/affiliation/show/` and
//!   `create/` (`AffiliationGetPostUpdateDeleteAPI.get`): paged
//!   `{value, label}`, searched by id and title, in id order (Django has no
//!   sort keys there).
//! - `GET dashboard/organisation/affiliation/list/` (`AffiliationListAPI`):
//!   every affiliation as `{id, title}`, by title, then id (W3-ORG-17:
//!   Django's order was the table's).

use std::collections::HashMap;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::{Where, fetch_in};
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::OrgsState;

/// One row of the dashboard list.
#[derive(Debug, sqlx::FromRow)]
struct Listed {
    id: String,
    title: String,
    created_by: String,
    updated_by: String,
    updated_at: NaiveDateTime,
    created_at: NaiveDateTime,
}

/// The dashboard list: sorted by title on request, id order by default.
pub const LIST: List = List {
    count_from: "FROM org_affiliation a",
    select: "SELECT a.id, a.title, cu.full_name AS created_by, uu.full_name AS updated_by, a.updated_at, a.created_at
             FROM org_affiliation a JOIN `user` cu ON cu.id = a.created_by JOIN `user` uu ON uu.id = a.updated_by",
    sort: SortMap(&[("title", &["a.title"])]),
    tiebreak: "a.id",
    default_order: "a.id ASC",
};

/// The organisation set's options: no sort keys, id order.
pub const OPTIONS: List = List {
    count_from: "FROM org_affiliation a",
    select: "SELECT a.id, a.title FROM org_affiliation a",
    sort: SortMap(&[]),
    tiebreak: "a.id",
    default_order: "a.id ASC",
};

/// `GET dashboard/affiliation/`.
pub async fn list(State(st): State<OrgsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.search(&["a.title"], PageQuery::parse(raw).search.as_deref());
    let page = LIST.fetch::<Listed>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    let sql =
        "SELECT affiliation_id, COUNT(*) FROM organization WHERE affiliation_id IN ({ids}) GROUP BY affiliation_id";
    let counts: HashMap<String, i64> =
        fetch_in::<(String, i64), _>(&st.core.pool, sql, &[], &ids).await?.into_iter().collect();
    let data: Vec<Value> = page
        .rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "title": r.title,
                "organization_count": counts.get(&r.id).copied().unwrap_or(0),
                "created_by": r.created_by,
                "updated_by": r.updated_by,
                "updated_at": drf_datetime(r.updated_at),
                "created_at": drf_datetime(r.created_at),
            })
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET .../institutes/org/affiliation/show/` and `create/`.
pub async fn options(State(st): State<OrgsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.search(&["a.id", "a.title"], PageQuery::parse(raw).search.as_deref());
    let page = OPTIONS.fetch::<(String, String)>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(|(id, title)| json!({"value": id, "label": title})).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET dashboard/organisation/affiliation/list/`.
pub async fn names(State(st): State<OrgsState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id, title FROM org_affiliation ORDER BY title, id").fetch_all(&st.core.pool).await?;
    let data: Vec<Value> = rows.into_iter().map(|(id, title)| json!({"id": id, "title": title})).collect();
    Ok(envelope::ok(&data))
}
