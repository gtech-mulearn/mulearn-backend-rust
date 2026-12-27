//! `POST roles/{id}/grants/preview/` and `PUT roles/{id}/grants/`: what a
//! new grant set would change, and saving it.
//!
//! The body is `{grants: [{permission, scope_rule}], reason?}`; the set
//! replaces the role's. A save keeps every rule of the editor: not the
//! Admins role, nothing on a label, each rule one the role's scope allows,
//! nothing added that the caller does not hold everywhere, `access.edit`
//! and `role.manage` always held by someone, and no save that takes the
//! caller's own `access.edit` away. An unchanged set writes nothing.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::{Body, CharSpec};
use platform::permission::audit::{AuditEntry, record};
use platform::permission::{Because, Permission, ScopeRule};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::model::{self, RoleRow};
use super::read::role_grants;
use super::rules::{self, OWN_ACCESS, Without};
use super::state::{self, GrantSet, grants_json};
use crate::RolesState;

/// The refusal of a body without a grant list.
pub const NOT_A_LIST: &str = "grants must be a list of {permission, scope_rule}.";

/// The differences between two grant sets.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Diff {
    /// Granted only in the new set.
    pub added: GrantSet,
    /// Granted only in the old set.
    pub removed: GrantSet,
    /// Granted in both with another rule: name to (old, new).
    pub changed: Vec<(String, String, String)>,
}

impl Diff {
    /// Nothing differs.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }

    /// The known permissions the new set grants anew or more widely: what
    /// the caller must hold.
    pub fn given(&self) -> Vec<Permission> {
        let changed = self.changed.iter().map(|(p, _, _)| p);
        self.added.keys().chain(changed).filter_map(|p| Permission::named(p)).collect()
    }

    /// The known permissions the new set no longer grants.
    pub fn taken(&self) -> Vec<Permission> {
        self.removed.keys().filter_map(|p| Permission::named(p)).collect()
    }
}

/// What changes from `old` to `new`.
///
/// ```
/// use roles::access::grants::diff;
/// use roles::access::state::GrantSet;
/// let set = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<GrantSet>();
/// let d = diff(&set(&[("a.x", "everywhere"), ("b.x", "assigned")]), &set(&[("b.x", "everywhere"), ("c.x", "assigned")]));
/// assert_eq!(d.added, set(&[("c.x", "assigned")]));
/// assert_eq!(d.removed, set(&[("a.x", "everywhere")]));
/// assert_eq!(d.changed, vec![("b.x".to_string(), "assigned".to_string(), "everywhere".to_string())]);
/// assert!(diff(&d.added, &d.added).is_empty());
/// ```
pub fn diff(old: &GrantSet, new: &GrantSet) -> Diff {
    let mut d = Diff::default();
    for (p, rule) in new {
        match old.get(p) {
            None => {
                d.added.insert(p.clone(), rule.clone());
            }
            Some(was) if was != rule => d.changed.push((p.clone(), was.clone(), rule.clone())),
            Some(_) => {}
        }
    }
    for (p, rule) in old {
        if !new.contains_key(p) {
            d.removed.insert(p.clone(), rule.clone());
        }
    }
    d
}

/// The grant list and reason of a body.
///
/// ```
/// use platform::form::Body;
/// use roles::access::grants::read;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// let (set, reason) = read(&body(json!({"grants": [{"permission": "voucher.view", "scope_rule": "everywhere"}], "reason": " audit "}))).unwrap();
/// assert_eq!(set.get("voucher.view").map(String::as_str), Some("everywhere"));
/// assert_eq!(reason.as_deref(), Some("audit"));
/// let text = |v| read(&body(v)).unwrap_err();
/// assert_eq!(text(json!({})), "grants must be a list of {permission, scope_rule}.");
/// assert_eq!(text(json!({"grants": [{"permission": "voucher.manage", "scope_rule": "everywhere"}]})), "Unknown permission: voucher.manage.");
/// assert_eq!(text(json!({"grants": [{"permission": "voucher.view", "scope_rule": "anywhere"}]})), "Unknown scope rule: anywhere.");
/// let twice = json!({"permission": "voucher.view", "scope_rule": "everywhere"});
/// assert_eq!(text(json!({"grants": [twice.clone(), twice]})), "voucher.view is listed twice.");
/// assert_eq!(text(json!({"grants": [], "x": 1})), "Unknown field: x.");
/// ```
///
/// # Errors
/// The first problem, as text.
pub fn read(body: &Body) -> Result<(GrantSet, Option<String>), String> {
    if let Some(key) = body.keys().find(|k| !["grants", "reason"].contains(k)) {
        return Err(format!("Unknown field: {key}."));
    }
    let items = body.get("grants").and_then(Value::as_array).ok_or_else(|| NOT_A_LIST.to_owned())?;
    let mut set = GrantSet::new();
    for item in items {
        let field = |key: &str| item.get(key).and_then(Value::as_str).map(str::trim);
        let (Some(name), Some(rule)) = (field("permission"), field("scope_rule")) else {
            return Err(NOT_A_LIST.to_owned());
        };
        let permission = Permission::named(name).ok_or_else(|| format!("Unknown permission: {name}."))?;
        let rule = ScopeRule::parse(rule).ok_or_else(|| format!("Unknown scope rule: {rule}."))?;
        if set.insert(permission.name().to_owned(), rule.name().to_owned()).is_some() {
            return Err(format!("{name} is listed twice."));
        }
    }
    let reason = body.char("reason", &CharSpec::optional(300), false).map_err(|m| format!("reason: {m}"))?;
    Ok((set, reason.filter(|r| !r.is_empty())))
}

/// Checks `wanted` on the locked role `row` against every rule, and returns
/// what it changes. `user` is the caller.
///
/// # Errors
/// The refusal, or a failed read.
pub async fn check(
    st: &RolesState,
    conn: &mut MySqlConnection,
    user: &AuthUser,
    row: &RoleRow,
    wanted: &GrantSet,
) -> ApiResult<Diff> {
    rules::writable(row)?;
    if row.marks() && !wanted.is_empty() {
        return Err(ApiError::bad(model::marker(&row.title)));
    }
    if let Some(text) = rules::fit(row.is_label(), row.scope(), &state::known(wanted)) {
        return Err(ApiError::bad(text));
    }
    let d = diff(&state::grant_set(&mut *conn, &row.id).await?, wanted);
    rules::no_escalation(&st.core.permissions, user, &d.given()).await?;
    let taken = d.taken();
    rules::keep_holders(&mut *conn, &taken, Without { role: Some(&row.id), ..Without::default() }).await?;
    if taken.contains(&Permission::AccessEdit) {
        let mine = st.core.permissions.explain(user.id()).await?;
        let through_role = |b: &Because| matches!(b, Because::Link { role_id, .. } if *role_id == row.id);
        let held_here = mine.iter().any(|s| s.held.permission == Permission::AccessEdit && through_role(&s.because));
        let elsewhere = mine.iter().any(|s| s.held.permission == Permission::AccessEdit && !through_role(&s.because));
        if held_here && !elsewhere {
            return Err(ApiError::Forbidden(OWN_ACCESS.to_owned()));
        }
    }
    Ok(d)
}

/// Writes `d` to the role's grants with its audit row (`undoes` for an
/// undo). The caller clears the grant caches after the commit.
///
/// # Errors
/// A failed query.
pub async fn write(
    conn: &mut MySqlConnection,
    actor: &str,
    row: &RoleRow,
    (d, wanted): (&Diff, &GrantSet),
    (reason, undoes): (Option<&str>, Option<&str>),
) -> sqlx::Result<()> {
    let before = state::grant_set(&mut *conn, &row.id).await?;
    for name in d.removed.keys() {
        sqlx::query("DELETE FROM role_grant WHERE role_id = ? AND permission = ?")
            .bind(&row.id)
            .bind(name)
            .execute(&mut *conn)
            .await?;
    }
    let now = now_micros();
    for (name, _, rule) in &d.changed {
        sqlx::query(
            "UPDATE role_grant SET scope_rule = ?, created_by = ?, created_at = ? WHERE role_id = ? AND permission = ?",
        )
        .bind(rule)
        .bind(actor)
        .bind(now)
        .bind(&row.id)
        .bind(name)
        .execute(&mut *conn)
        .await?;
    }
    for (name, rule) in &d.added {
        sqlx::query("INSERT INTO role_grant (id, role_id, permission, scope_rule, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(&row.id)
            .bind(name)
            .bind(rule)
            .bind(actor)
            .bind(now)
            .execute(&mut *conn)
            .await?;
    }
    let entry = AuditEntry {
        actor: Some(actor),
        action: "role.grants",
        role_id: Some(&row.id),
        before: Some(grants_json(&before)),
        after: Some(grants_json(wanted)),
        reason,
        undoes,
        ..AuditEntry::default()
    };
    record(conn, &entry).await.map(drop)
}

/// The body of `bytes`, read as a grant list (400 on any problem).
fn body(headers: &HeaderMap, bytes: &[u8]) -> ApiResult<(GrantSet, Option<String>)> {
    read(&Body::parse_object(headers, bytes)?).map_err(ApiError::bad)
}

/// The preview answer of `d` for a role with `holders` people.
///
/// ```
/// use roles::access::grants::{diff, preview_json};
/// use roles::access::state::GrantSet;
/// let new = GrantSet::from([("voucher.view".to_string(), "everywhere".to_string())]);
/// assert_eq!(preview_json(&diff(&GrantSet::new(), &new), 3), serde_json::json!({
///     "added": [{"permission": "voucher.view", "scope_rule": "everywhere"}], "removed": [], "changed": [], "holders": 3
/// }));
/// ```
pub fn preview_json(d: &Diff, holders: i64) -> Value {
    let changed: Vec<Value> =
        d.changed.iter().map(|(p, from, to)| json!({"permission": p, "from": from, "to": to})).collect();
    json!({"added": grants_json(&d.added), "removed": grants_json(&d.removed), "changed": changed, "holders": holders})
}

/// `POST roles/{id}/grants/preview/`: the checks of a save, nothing written.
pub async fn preview(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let (wanted, _) = body(&headers, &bytes)?;
    let mut conn = st.core.pool.acquire().await?;
    let row =
        model::role_row(&mut conn, &id).await?.ok_or_else(|| ApiError::NotFoundText(model::NO_ROLE.to_owned()))?;
    let d = check(&st, &mut conn, &user, &row, &wanted).await?;
    Ok(ok(&preview_json(&d, row.holders)))
}

/// `PUT roles/{id}/grants/`.
pub async fn save(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let (wanted, reason) = body(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let row = model::locked_role(&mut tx, &id, true).await?;
    let d = check(&st, &mut tx, &user, &row, &wanted).await?;
    if !d.is_empty() {
        write(&mut tx, user.id(), &row, (&d, &wanted), (reason.as_deref(), None)).await?;
    }
    let after =
        model::role_row(&mut tx, &row.id).await?.ok_or_else(|| ApiError::NotFoundText(model::NO_ROLE.to_owned()))?;
    let grants = role_grants(&mut tx, &row.id).await?;
    tx.commit().await?;
    if !d.is_empty() {
        st.core.permissions.grants_changed().await;
    }
    Ok(ok_with(&Message::general("Grants saved."), &json!({"role": after.json(), "grants": grants})))
}
