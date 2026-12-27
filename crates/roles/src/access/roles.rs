//! `POST roles/`, `PATCH roles/{id}/` and `DELETE roles/{id}/`: new access
//! roles, renames and descriptions, and deletes.
//!
//! - A new role is of kind `access`, with the scope kind asked for and a
//!   key made from its title (`_2`, `_3`, ... when taken); the key never
//!   changes after.
//! - Titles follow the roles page's rules ([`crate::write`]): 1 to 75
//!   characters, not a system title, not another role's (folded).
//! - A locked role keeps its title and is never deleted; the Admins role's
//!   description may change, nothing else. A role is deleted only while no
//!   link still in force (held or awaiting verification, not taken back,
//!   not expired) and no capability grant uses it; its grants, and the
//!   links taken back or expired, go with it, the grants recorded in the
//!   audit row and the links' history kept in the audit trail.
//! - A role with grants is not made an interest group's member role
//!   ([`refuse_granting_marker`]).
//! - Each change writes the roles module's audit row (W3-ROL-23) and an
//!   `access_audit` row; Discord hears of a create, a rename or a delete,
//!   as from the roles page.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors};
use platform::in_use;
use platform::permission::audit::{AuditEntry, record};
use platform::permission::seed::slug;
use platform::permission::{Permission, ScopeKind};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::model::{self, RoleRow};
use super::rules::ADMINS_READ_ONLY;
use super::state::{self, grants_json};
use crate::write::{audited, refuse_granting_marker, refuse_title, renamed, unique};
use crate::{RolesState, system};

/// What blocks a delete: the role's links still in force (held or awaiting
/// verification) and the capability grants naming it.
pub const IN_FORCE: &str = concat!(
    "SELECT (SELECT COUNT(*) FROM user_role_link l WHERE l.role_id = ? AND ",
    platform::link_in_force!("l"),
    "), (SELECT COUNT(*) FROM dynamic_role WHERE role = ?)"
);

/// The body keys of a create.
pub const CREATE_FIELDS: [&str; 3] = ["title", "description", "scope_kind"];
/// The body keys of an edit.
pub const UPDATE_FIELDS: [&str; 2] = ["title", "description"];

const TITLE: CharSpec = CharSpec::text(75);
const DESCRIPTION: CharSpec = CharSpec::optional(300);

/// A checked create or edit; `None` keeps the stored value.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Input {
    /// `title`, trimmed.
    pub title: Option<String>,
    /// `description`; `Some(None)` clears it.
    pub description: Option<Option<String>>,
    /// `scope_kind`, required to create.
    pub scope: Option<ScopeKind>,
}

/// Reads a create (`creating`) or an edit: unknown keys first, then each
/// field, errors as `general: [{field: [message]}]`.
///
/// ```
/// use platform::form::Body;
/// use platform::permission::ScopeKind;
/// use roles::access::roles::read;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// let i = read(&body(json!({"title": " Mentors desk ", "scope_kind": "ig"})), true).unwrap();
/// assert_eq!((i.title.as_deref(), i.scope), (Some("Mentors desk"), Some(ScopeKind::Ig)));
/// assert!(read(&body(json!({"title": "x"})), true).is_err(), "scope_kind is required");
/// assert!(read(&body(json!({"title": "x", "scope_kind": "planet"})), true).is_err());
/// assert!(read(&body(json!({"scope_kind": "ig"})), false).is_err(), "an edit takes no scope");
/// assert_eq!(read(&body(json!({"description": null})), false).unwrap().description, Some(None));
/// ```
///
/// # Errors
/// The field errors.
pub fn read(body: &Body, creating: bool) -> ApiResult<Input> {
    let fields: &[&str] = if creating { &CREATE_FIELDS } else { &UPDATE_FIELDS };
    if let Some(e) = body.unknown_fields(fields) {
        return Err(e.into_general_error());
    }
    let mut e = Errors::default();
    let mut input = Input::default();
    match body.char("title", &TITLE, creating) {
        Ok(title) => input.title = title,
        Err(m) => e.add("title", m),
    }
    if body.get("description").is_some() {
        match body.char("description", &DESCRIPTION, false) {
            Ok(d) => input.description = Some(d.filter(|d| !d.is_empty())),
            Err(m) => e.add("description", m),
        }
    }
    if creating {
        match body.char("scope_kind", &CharSpec::text(16), true) {
            Ok(Some(name)) => match ScopeKind::parse(&name) {
                Some(kind) => input.scope = Some(kind),
                None => e.add("scope_kind", format!("\"{name}\" is not a valid choice.")),
            },
            Ok(None) => {}
            Err(m) => e.add("scope_kind", m),
        }
    }
    if e.is_empty() { Ok(input) } else { Err(e.into_general_error()) }
}

/// A key for `title` no role holds: its slug, or the slug with `_2`,
/// `_3`, ... (cut to fit 64 characters).
async fn free_key(conn: &mut MySqlConnection, title: &str) -> sqlx::Result<String> {
    let base = slug(title);
    let taken: Vec<String> = sqlx::query_scalar("SELECT role_key FROM role WHERE role_key = ? OR role_key LIKE ?")
        .bind(&base)
        .bind(format!("{}\\_%", base.replace('_', "\\_")))
        .fetch_all(conn)
        .await?;
    Ok(pick_key(&base, &taken))
}

/// The first of `base`, `base_2`, `base_3`, ... not in `taken`. Among
/// `taken.len() + 1` distinct candidates one is always free, so the search
/// is bounded.
///
/// ```
/// let taken = vec!["desk".to_string(), "desk_2".to_string()];
/// assert_eq!(roles::access::roles::pick_key("desk", &taken), "desk_3");
/// assert_eq!(roles::access::roles::pick_key("lab", &taken), "lab");
/// ```
pub fn pick_key(base: &str, taken: &[String]) -> String {
    (1..=taken.len() + 1)
        .map(|n| if n == 1 { base.to_owned() } else { format!("{base}_{n}") })
        .find(|key| !taken.contains(key))
        .unwrap_or_else(|| base.to_owned())
}

/// The roles module's audit row of a role change.
fn module_entry<'a>(action: Action, actor: &'a str, id: &'a str, old: Option<Value>, new: Option<Value>) -> Entry<'a> {
    Entry {
        action,
        actor_id: actor,
        subject_id: None,
        ig_id: None,
        entity_name: "role",
        entity_id: id,
        old_data: old,
        new_data: new,
        remarks: None,
    }
}

/// `POST roles/`.
pub async fn create(
    State(st): State<RolesState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let input = read(&Body::parse_object(&headers, &bytes)?, true)?;
    let (title, description) = (input.title.unwrap_or_default(), input.description.flatten());
    let scope = input.scope.unwrap_or(ScopeKind::None);
    let mut tx = st.core.pool.begin().await?;
    refuse_title(&mut tx, &title, "").await?;
    let key = free_key(&mut tx, &title).await?;
    let (id, now) = (uuid::Uuid::new_v4().to_string(), now_micros());
    sqlx::query(
        "INSERT INTO role (id, title, role_key, kind, scope_kind, is_locked, description, updated_by, updated_at, \
         created_by, created_at, is_execom_role) VALUES (?, ?, ?, 'access', ?, 0, ?, ?, ?, ?, ?, 0)",
    )
    .bind(&id)
    .bind(&title)
    .bind(&key)
    .bind(scope.name())
    .bind(&description)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(unique)?;
    let row = model::role_row(&mut tx, &id).await?.ok_or_else(|| ApiError::NotFoundText(model::NO_ROLE.to_owned()))?;
    audit::record(
        &mut tx,
        module_entry(Action::RoleCreate, user.id(), &id, None, Some(audited(&title, description.as_deref(), false))),
    )
    .await?;
    let entry = AuditEntry {
        actor: Some(user.id()),
        action: "role.create",
        role_id: Some(&id),
        after: Some(state::role(&row)),
        ..AuditEntry::default()
    };
    record(&mut tx, &entry).await?;
    tx.commit().await?;
    st.core.webhooks.general_update("role", "create", &[&title]);
    Ok(ok_with(&Message::general("Role created."), &json!({"role": row.json()})))
}

/// `PATCH roles/{id}/`.
pub async fn update(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let input = read(&Body::parse_object(&headers, &bytes)?, false)?;
    let mut tx = st.core.pool.begin().await?;
    let before = model::locked_role(&mut tx, &id, true).await?;
    let new_title = input.title.filter(|t| *t != before.title);
    if let Some(title) = &new_title {
        if before.read_only() {
            return Err(ApiError::bad(ADMINS_READ_ONLY));
        }
        if before.is_locked || system::is_reserved(&mut tx, &before.title).await? {
            return Err(ApiError::bad(system::no_rename(&before.title)));
        }
        refuse_title(&mut tx, title, &before.id).await?;
    }
    let title = new_title.clone().unwrap_or_else(|| before.title.clone());
    let description = input.description.unwrap_or_else(|| before.description.clone());
    if title == before.title && description == before.description {
        return Ok(ok_with(&Message::general("Role updated."), &json!({"role": before.json()})));
    }
    refuse_granting_marker(&mut tx, &before.id, (&title, before.execom, description.as_deref())).await?;
    sqlx::query("UPDATE role SET title = ?, description = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&title)
        .bind(&description)
        .bind(user.id())
        .bind(now_micros())
        .bind(&before.id)
        .execute(&mut *tx)
        .await
        .map_err(unique)?;
    let after =
        model::role_row(&mut tx, &before.id).await?.ok_or_else(|| ApiError::NotFoundText(model::NO_ROLE.to_owned()))?;
    save_update(&mut tx, user.id(), &before, &after, None).await?;
    let holders: Vec<String> = sqlx::query_scalar("SELECT DISTINCT user_id FROM user_role_link WHERE role_id = ?")
        .bind(&before.id)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    if new_title.is_some() {
        renamed(&st.core, &holders, &after.title, &before.title).await;
    }
    Ok(ok_with(&Message::general("Role updated."), &json!({"role": after.json()})))
}

/// The audit rows of an edit from `before` to `after` (an undo names the
/// entry it reverses in `undoes`).
///
/// # Errors
/// A failed insert.
pub async fn save_update(
    conn: &mut MySqlConnection,
    actor: &str,
    before: &RoleRow,
    after: &RoleRow,
    undoes: Option<&str>,
) -> sqlx::Result<()> {
    let old = audited(&before.title, before.description.as_deref(), before.execom);
    let new = audited(&after.title, after.description.as_deref(), after.execom);
    audit::record(&mut *conn, module_entry(Action::RoleUpdate, actor, &before.id, Some(old), Some(new))).await?;
    let entry = AuditEntry {
        actor: Some(actor),
        action: "role.update",
        role_id: Some(&before.id),
        before: Some(state::role(before)),
        after: Some(state::role(after)),
        undoes,
        ..AuditEntry::default()
    };
    record(conn, &entry).await.map(drop)
}

/// `DELETE roles/{id}/`.
pub async fn delete(State(st): State<RolesState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::AccessEdit).await?;
    let mut tx = st.core.pool.begin().await?;
    let row = model::locked_role(&mut tx, &id, true).await?;
    let grants = remove(&mut tx, user.id(), &row, None).await?;
    tx.commit().await?;
    st.core.webhooks.general_update("role", "delete", &[&row.title]);
    if grants {
        st.core.permissions.grants_changed().await;
    }
    Ok(ok_with(&Message::general("Role deleted."), &json!({})))
}

/// Deletes the locked role `row` when nothing uses it, with its audit
/// rows; whether it had grants (the grant caches must then be cleared).
///
/// # Errors
/// A locked role, a role in use, or a failed query.
pub async fn remove(conn: &mut MySqlConnection, actor: &str, row: &RoleRow, undoes: Option<&str>) -> ApiResult<bool> {
    if row.is_locked || system::is_reserved(&mut *conn, &row.title).await? {
        return Err(ApiError::bad(system::no_delete(&row.title)));
    }
    let (links, capabilities): (i64, i64) =
        sqlx::query_as(IN_FORCE).bind(&row.id).bind(&row.id).fetch_one(&mut *conn).await?;
    if let Some(text) = in_use::refusal("role", &[("role links", links), ("capability grants", capabilities)]) {
        return Err(ApiError::bad(text));
    }
    let grants = state::grant_set(&mut *conn, &row.id).await?;
    sqlx::query("DELETE FROM role WHERE id = ?").bind(&row.id).execute(&mut *conn).await?;
    let old = audited(&row.title, row.description.as_deref(), row.execom);
    audit::record(&mut *conn, module_entry(Action::RoleDelete, actor, &row.id, Some(old), None)).await?;
    let mut before = state::role(row);
    before["grants"] = grants_json(&grants);
    let entry = AuditEntry {
        actor: Some(actor),
        action: "role.delete",
        role_id: Some(&row.id),
        before: Some(before),
        undoes,
        ..AuditEntry::default()
    };
    record(conn, &entry).await?;
    Ok(!grants.is_empty())
}
