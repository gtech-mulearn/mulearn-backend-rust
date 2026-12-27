//! `GET people/{user_id}/`, `GET check/` and `GET permissions/{name}/`:
//! one person's links, direct grants and what they may do with the reason
//! for each; whether someone may do one thing, and why; and who holds a
//! permission. Decisions come from the grant tables
//! ([`platform::permission::Permissions::explain`]).

use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasher;

use axum::extract::{Path, Query, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::permission::{Access, Because, Effective, Permission, Sourced};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::model::{self, NO_GROUP, NO_PERMISSION, RoleRow, pick, time};
use super::read::{entry, holders_of};
use super::state::{DIRECT_SELECT, Direct};
use crate::RolesState;

/// One link of a person, any state.
#[derive(Debug, sqlx::FromRow)]
struct LinkRow {
    id: String,
    role_id: String,
    ig_id: Option<String>,
    verified: bool,
    is_active: bool,
    revoked_at: Option<NaiveDateTime>,
    expires_at: Option<NaiveDateTime>,
    assigned_by: Option<String>,
    created_at: NaiveDateTime,
}

/// The reasons behind grants: role references by role id.
async fn role_refs(conn: &mut MySqlConnection, ids: &[&str]) -> sqlx::Result<BTreeMap<String, RoleRow>> {
    holders_of(conn, ids).await
}

/// `because` entries for `sourced`, each with the rule it carries.
fn because(sourced: &[&Sourced], roles: &BTreeMap<String, RoleRow>) -> Vec<Value> {
    sourced
        .iter()
        .map(|s| match &s.because {
            Because::Link { role_id, link_id } => json!({
                "role": roles.get(role_id).map_or_else(|| json!({"id": role_id}), RoleRow::reference),
                "link_id": link_id,
                "scope_rule": s.held.rule.name(),
            }),
            Because::Direct { id } => json!({"direct": id, "scope_rule": s.held.rule.name()}),
        })
        .collect()
}

/// The groups and roles `sourced` names.
async fn named(
    conn: &mut MySqlConnection,
    sourced: &[Sourced],
) -> sqlx::Result<(HashMap<String, Value>, BTreeMap<String, RoleRow>)> {
    let igs: Vec<&str> = sourced.iter().filter_map(|s| s.held.ig.as_deref()).collect();
    let groups = model::groups(conn, &igs).await?;
    let role_ids: Vec<&str> = sourced
        .iter()
        .filter_map(|s| match &s.because {
            Because::Link { role_id, .. } => Some(role_id.as_str()),
            Because::Direct { .. } => None,
        })
        .collect();
    Ok((groups, role_refs(conn, &role_ids).await?))
}

/// `GET people/{user_id}/`.
pub async fn person(State(st): State<RolesState>, user: AuthUser, Path(user_id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessView).await?;
    let mut conn = st.core.pool.acquire().await?;
    let who = model::person(&mut conn, &user_id).await?;
    let uid = who["id"].as_str().unwrap_or_default().to_owned();
    let now = chrono::Utc::now().naive_utc();
    let links: Vec<LinkRow> = sqlx::query_as(
        "SELECT id, role_id, ig_id, verified, is_active, revoked_at, expires_at, assigned_by, created_at \
         FROM user_role_link WHERE user_id = ? ORDER BY created_at, id",
    )
    .bind(&uid)
    .fetch_all(&mut *conn)
    .await?;
    let direct: Vec<Direct> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{DIRECT_SELECT} WHERE user_id = ? ORDER BY created_at, id")))
            .bind(&uid)
            .fetch_all(&mut *conn)
            .await?;
    let sourced = st.core.permissions.explain(&uid).await?;
    let (mut groups, mut roles) = named(&mut conn, &sourced).await?;
    let role_ids: Vec<&str> = links.iter().map(|l| l.role_id.as_str()).collect();
    roles.extend(role_refs(&mut conn, &role_ids).await?);
    let igs: Vec<&str> = links
        .iter()
        .filter_map(|l| l.ig_id.as_deref())
        .chain(direct.iter().filter_map(|d| d.ig_id.as_deref()))
        .collect();
    groups.extend(model::groups(&mut conn, &igs).await?);
    let people_ids: Vec<&str> = links
        .iter()
        .filter_map(|l| l.assigned_by.as_deref())
        .chain(direct.iter().filter_map(|d| d.created_by.as_deref()))
        .collect();
    let people = model::people(&mut conn, &people_ids).await?;
    let links: Vec<Value> = links
        .iter()
        .map(|l| {
            json!({
                "link_id": l.id,
                "role": roles.get(&l.role_id).map_or_else(|| json!({"id": l.role_id}), RoleRow::reference),
                "ig": pick(&groups, l.ig_id.as_deref()),
                "state": if l.verified { "held" } else { "pending" },
                "inactive": !l.is_active,
                "revoked": l.revoked_at.is_some(),
                "expired": l.expires_at.is_some_and(|t| t <= now),
                "assigned_by": pick(&people, l.assigned_by.as_deref()),
                "created_at": time(Some(l.created_at)),
                "expires_at": time(l.expires_at),
                "revoked_at": time(l.revoked_at),
            })
        })
        .collect();
    let direct: Vec<Value> = direct.iter().map(|d| direct_json(d, &groups, &people, now)).collect();
    Ok(ok(&json!({"user": who, "links": links, "direct": direct, "effective": effective(&sourced, &groups, &roles)})))
}

/// A direct grant as the contract writes it.
pub fn direct_json<S: BuildHasher>(
    d: &Direct,
    groups: &HashMap<String, Value, S>,
    people: &HashMap<String, Value, S>,
    now: NaiveDateTime,
) -> Value {
    json!({
        "id": d.id,
        "permission": d.permission,
        "scope_rule": d.scope_rule,
        "ig": pick(groups, d.ig_id.as_deref()),
        "reason": d.reason,
        "expires_at": time(d.expires_at),
        "expired": d.expired(now),
        "created_by": pick(people, d.created_by.as_deref()),
        "created_at": time(Some(d.created_at)),
    })
}

/// Every permission `sourced` gives, in catalogue order: where, and because
/// of which grants.
fn effective(sourced: &[Sourced], groups: &HashMap<String, Value>, roles: &BTreeMap<String, RoleRow>) -> Vec<Value> {
    let folded = Effective::from_held(sourced.iter().map(|s| s.held.clone()));
    folded
        .held()
        .into_iter()
        .map(|(permission, access)| {
            let from: Vec<&Sourced> = sourced.iter().filter(|s| s.held.permission == permission).collect();
            json!({
                "permission": permission.name(),
                "scope": model::scope(access, groups),
                "because": because(&from, roles),
            })
        })
        .collect()
}

/// `check/`'s query.
#[derive(Debug, Deserialize)]
pub struct CheckQuery {
    /// The person.
    pub user: Option<String>,
    /// The permission's name.
    pub permission: Option<String>,
    /// An interest group, to ask about one place.
    pub ig: Option<String>,
}

/// `GET check/?user=&permission=&ig=`.
pub async fn check(State(st): State<RolesState>, user: AuthUser, Query(q): Query<CheckQuery>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessView).await?;
    let permission = q
        .permission
        .as_deref()
        .and_then(|p| Permission::named(p.trim()))
        .ok_or_else(|| ApiError::bad(NO_PERMISSION))?;
    let mut conn = st.core.pool.acquire().await?;
    let who = model::person(&mut conn, q.user.as_deref().unwrap_or_default().trim()).await?;
    let ig = match q.ig.as_deref().map(str::trim).filter(|i| !i.is_empty()) {
        Some(id) => Some(model::groups(&mut conn, &[id]).await?.remove(id).ok_or_else(|| ApiError::bad(NO_GROUP))?),
        None => None,
    };
    let ig_id = ig.as_ref().and_then(|g| g["id"].as_str()).map(str::to_owned);
    let sourced = st.core.permissions.explain(who["id"].as_str().unwrap_or_default()).await?;
    let mine: Vec<Sourced> = sourced.into_iter().filter(|s| s.held.permission == permission).collect();
    let access = Effective::from_held(mine.iter().map(|s| s.held.clone())).access(permission);
    let applies = |s: &&Sourced| match (&ig_id, &s.held.ig) {
        (Some(want), Some(have)) => want == have,
        (Some(_), None) => s.held.rule != platform::permission::ScopeRule::Assigned,
        (None, _) => true,
    };
    let reasons: Vec<&Sourced> = mine.iter().filter(applies).collect();
    let allowed = match &ig_id {
        Some(id) => access.covers_ig(id),
        None => access != Access::Nowhere,
    };
    let (groups, roles) = named(&mut conn, &mine).await?;
    Ok(ok(&json!({
        "user": who,
        "permission": permission.name(),
        "ig": ig,
        "allowed": allowed,
        "scope": model::scope(&access, &groups),
        "because": if allowed { because(&reasons, &roles) } else { Vec::new() },
    })))
}

/// `GET permissions/{name}/`: the roles that grant it, with their holder
/// counts, and its direct grants.
pub async fn permission(State(st): State<RolesState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessView).await?;
    let permission = Permission::named(&name).ok_or_else(|| ApiError::NotFoundText(NO_PERMISSION.to_owned()))?;
    let mut conn = st.core.pool.acquire().await?;
    let grants: Vec<(String, String)> =
        sqlx::query_as("SELECT role_id, CAST(scope_rule AS CHAR) FROM role_grant WHERE permission = ?")
            .bind(permission.name())
            .fetch_all(&mut *conn)
            .await?;
    let ids: Vec<&str> = grants.iter().map(|(id, _)| id.as_str()).collect();
    let roles = holders_of(&mut conn, &ids).await?;
    let mut by_role: Vec<(&RoleRow, &str)> =
        grants.iter().filter_map(|(id, rule)| roles.get(id).map(|r| (r, rule.as_str()))).collect();
    by_role.sort_by(|a, b| (&a.0.title, &a.0.id).cmp(&(&b.0.title, &b.0.id)));
    let roles_json: Vec<Value> = by_role
        .iter()
        .map(|(r, rule)| json!({"role": r.reference(), "scope_rule": rule, "holders": r.holders}))
        .collect();
    let now = chrono::Utc::now().naive_utc();
    let direct: Vec<Direct> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{DIRECT_SELECT} WHERE permission = ? AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP()) ORDER BY created_at, id"
    )))
    .bind(permission.name())
    .fetch_all(&mut *conn)
    .await?;
    let users: Vec<&str> = direct
        .iter()
        .map(|d| d.user_id.as_str())
        .chain(direct.iter().filter_map(|d| d.created_by.as_deref()))
        .collect();
    let people = model::people(&mut conn, &users).await?;
    let igs: Vec<&str> = direct.iter().filter_map(|d| d.ig_id.as_deref()).collect();
    let groups = model::groups(&mut conn, &igs).await?;
    let direct: Vec<Value> = direct
        .iter()
        .map(|d| {
            let mut v = direct_json(d, &groups, &people, now);
            v["user"] = pick(&people, Some(&d.user_id));
            v
        })
        .collect();
    Ok(ok(&json!({"permission": entry(permission), "roles": roles_json, "direct": direct})))
}
