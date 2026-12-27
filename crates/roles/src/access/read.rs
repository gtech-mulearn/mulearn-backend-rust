//! `GET catalogue/`, `GET roles/`, `GET roles/{id}/` and `GET
//! roles/{id}/people/`: the permission catalogue, every role with its
//! counts, one role with its grants and the rules each permission may use
//! on it, and the people holding it (paged).

use std::collections::BTreeMap;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::catalogue::BUNDLES;
use platform::permission::{Permission, RULES, ScopeKind, ScopeRule};
use platform::sql::{Arg, Where};
use serde_json::{Value, json};

use super::model::{self, NO_ROLE, ROLE_SELECT, RoleRow, pick, time};
use super::rules::role_rules;
use crate::RolesState;

/// One catalogue entry: `{name, area, label, sensitive, scopes}`.
///
/// ```
/// use platform::permission::Permission;
/// let entry = roles::access::read::entry(Permission::IgEdit);
/// assert_eq!(entry, serde_json::json!({
///     "name": "ig.edit", "area": "ig", "label": Permission::IgEdit.rule().label,
///     "sensitive": false, "scopes": ["none", "ig"]
/// }));
/// ```
pub fn entry(permission: Permission) -> Value {
    let rule = permission.rule();
    let scopes: Vec<&str> = rule.scopes().iter().map(|k| k.name()).collect();
    json!({"name": rule.name, "area": rule.area(), "label": rule.label, "sensitive": rule.sensitive, "scopes": scopes})
}

/// The catalogue answer.
///
/// ```
/// let c = roles::access::read::catalogue_json();
/// assert_eq!(c["permissions"].as_array().unwrap().len(), platform::permission::Permission::ALL.len());
/// assert_eq!(c["scope_rules"][0], "everywhere");
/// assert_eq!(c["scope_kinds"][2], "ig_campus");
/// assert_eq!(c["role_kinds"], serde_json::json!(["access", "label", "system"]));
/// assert!(c["bundles"].as_array().unwrap().iter().any(|b| b["name"] == "voucher.manage"));
/// ```
pub fn catalogue_json() -> Value {
    let permissions: Vec<Value> = RULES.iter().map(|r| entry(r.permission)).collect();
    let bundles: Vec<Value> = BUNDLES
        .iter()
        .map(|b| {
            let actions: Vec<&str> = b.actions.iter().map(|p| p.name()).collect();
            json!({"name": b.name, "label": b.label, "actions": actions})
        })
        .collect();
    let rules: Vec<&str> = ScopeRule::ALL.iter().map(|r| r.name()).collect();
    let kinds: Vec<&str> = ScopeKind::ALL.iter().map(|k| k.name()).collect();
    json!({
        "permissions": permissions,
        "bundles": bundles,
        "scope_rules": rules,
        "scope_kinds": kinds,
        "role_kinds": ["access", "label", "system"],
    })
}

/// `GET catalogue/`.
pub async fn catalogue(State(st): State<RolesState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessView).await?;
    Ok(ok(&catalogue_json()))
}

/// `GET roles/`: every role, by title.
pub async fn roles(State(st): State<RolesState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessView).await?;
    let rows: Vec<RoleRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{ROLE_SELECT} ORDER BY r.title, r.id")))
        .fetch_all(&st.core.pool)
        .await?;
    let roles: Vec<Value> = rows.iter().map(RoleRow::json).collect();
    Ok(ok(&json!({"roles": roles})))
}

/// The rules each permission may use on a role ([`role_rules`]):
/// `{name: [rule, ...]}`, only permissions with at least one; none for a
/// role that takes no grants (a label, or a role that only marks accounts).
///
/// ```
/// use platform::permission::ScopeKind;
/// use roles::access::read::allowed;
/// let campus = allowed(false, ScopeKind::Campus);
/// assert_eq!(campus["campus.read"], serde_json::json!(["own_campus"]));
/// // Held unscoped today, so any role may give it everywhere.
/// assert_eq!(campus["voucher.view"], serde_json::json!(["everywhere"]));
/// assert!(allowed(false, ScopeKind::Zone).get("campus.read").is_none());
/// assert_eq!(allowed(false, ScopeKind::None)["voucher.view"], serde_json::json!(["everywhere"]));
/// assert!(allowed(true, ScopeKind::None).as_object().unwrap().is_empty());
/// // Sensitive: only on a role of scope none.
/// assert_eq!(allowed(false, ScopeKind::None)["access.edit"], serde_json::json!(["everywhere"]));
/// assert!(allowed(false, ScopeKind::Ig).get("access.edit").is_none());
/// ```
pub fn allowed(takes_none: bool, scope: ScopeKind) -> Value {
    let mut map = serde_json::Map::new();
    if takes_none {
        return Value::Object(map);
    }
    for permission in Permission::ALL {
        let rules: Vec<&str> = role_rules(*permission, scope).iter().map(|r| r.name()).collect();
        if !rules.is_empty() {
            map.insert(permission.name().to_owned(), json!(rules));
        }
    }
    Value::Object(map)
}

/// One stored grant of a role.
#[derive(Debug, sqlx::FromRow)]
struct GrantRow {
    permission: String,
    scope_rule: String,
    created_by: Option<String>,
    created_at: NaiveDateTime,
}

/// A role's grants, in catalogue order (names the code no longer knows
/// last), each with who made it.
///
/// # Errors
/// A failed query.
pub async fn role_grants(conn: &mut sqlx::MySqlConnection, role_id: &str) -> sqlx::Result<Vec<Value>> {
    let mut rows: Vec<GrantRow> = sqlx::query_as(
        "SELECT permission, CAST(scope_rule AS CHAR) AS scope_rule, created_by, created_at FROM role_grant WHERE role_id = ?",
    )
    .bind(role_id)
    .fetch_all(&mut *conn)
    .await?;
    let order = |name: &str| Permission::named(name).map_or(usize::MAX, |p| p as usize);
    rows.sort_by(|a, b| (order(&a.permission), &a.permission).cmp(&(order(&b.permission), &b.permission)));
    let ids: Vec<&str> = rows.iter().filter_map(|r| r.created_by.as_deref()).collect();
    let people = model::people(conn, &ids).await?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "permission": r.permission,
                "scope_rule": r.scope_rule,
                "created_by": pick(&people, r.created_by.as_deref()),
                "created_at": time(Some(r.created_at)),
            })
        })
        .collect())
}

/// `GET roles/{id}/`.
pub async fn role(State(st): State<RolesState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessView).await?;
    let mut conn = st.core.pool.acquire().await?;
    let row = model::role_row(&mut conn, &id).await?.ok_or_else(|| ApiError::NotFoundText(NO_ROLE.to_owned()))?;
    let grants = role_grants(&mut conn, &row.id).await?;
    Ok(ok(
        &json!({"role": row.json(), "grants": grants, "allowed": allowed(row.is_label() || row.marks(), row.scope())}),
    ))
}

/// One held link of a role.
#[derive(Debug, sqlx::FromRow)]
struct Holder {
    link_id: String,
    user_id: String,
    muid: String,
    full_name: String,
    ig_id: Option<String>,
    assigned_by: Option<String>,
    created_at: NaiveDateTime,
    expires_at: Option<NaiveDateTime>,
}

/// The holders list: by name by default.
pub const HOLDERS: List = List {
    count_from: "FROM user_role_link l JOIN `user` u ON u.id = l.user_id",
    select: "SELECT l.id AS link_id, u.id AS user_id, u.muid, u.full_name, l.ig_id, l.assigned_by, l.created_at, \
             l.expires_at FROM user_role_link l JOIN `user` u ON u.id = l.user_id",
    sort: SortMap(&[
        ("muid", &["u.muid"]),
        ("full_name", &["u.full_name"]),
        ("created_at", &["l.created_at"]),
        ("expires_at", &["l.expires_at"]),
    ]),
    tiebreak: "l.id",
    default_order: "u.full_name ASC, l.id ASC",
};

/// `GET roles/{id}/people/`: the held links, searched by muid and name.
pub async fn people(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessView).await?;
    let mut conn = st.core.pool.acquire().await?;
    let row = model::role_row(&mut conn, &id).await?.ok_or_else(|| ApiError::NotFoundText(NO_ROLE.to_owned()))?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.and("l.role_id = ?", [Arg::Str(row.id.clone())])
        .and(platform::held_link!("l"), [])
        .search(&["u.muid", "u.full_name"], PageQuery::parse(raw).search.as_deref());
    let page = HOLDERS.fetch::<Holder>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let assigners: Vec<&str> = page.rows.iter().filter_map(|h| h.assigned_by.as_deref()).collect();
    let people = model::people(&mut conn, &assigners).await?;
    let igs: Vec<&str> = page.rows.iter().filter_map(|h| h.ig_id.as_deref()).collect();
    let groups = model::groups(&mut conn, &igs).await?;
    let data: Vec<Value> = page
        .rows
        .iter()
        .map(|h| {
            json!({
                "link_id": h.link_id,
                "user": {"id": h.user_id, "muid": h.muid, "full_name": h.full_name},
                "ig": pick(&groups, h.ig_id.as_deref()),
                "assigned_by": pick(&people, h.assigned_by.as_deref()),
                "created_at": time(Some(h.created_at)),
                "expires_at": time(h.expires_at),
            })
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// Holders of each role in `ids`, for answers that list roles by grant.
///
/// # Errors
/// A failed query.
pub async fn holders_of(conn: &mut sqlx::MySqlConnection, ids: &[&str]) -> sqlx::Result<BTreeMap<String, RoleRow>> {
    let rows: Vec<RoleRow> =
        platform::sql::fetch_in(conn, &format!("{ROLE_SELECT} WHERE r.id IN ({{ids}})"), &[], ids).await?;
    Ok(rows.into_iter().map(|r| (r.id.clone(), r)).collect())
}
