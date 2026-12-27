//! `POST dashboard/roles/`, `PATCH` and `DELETE dashboard/roles/{roles_id}/`
//! (`RoleAPI.post`, `.patch`, `.delete`; `RoleDashboardSerializer`).
//!
//! - The body's `title` (trimmed, 1 to 75 characters, required to create),
//!   `description` (at most 300, may be null) and `is_execom_role` are read;
//!   anything else (`id`, `created_by`, `members`, ...) is ignored (W3-ROL-5:
//!   Django created roles without a title, and a `created_by` in an edit was
//!   a 500). Field errors are `general: [{field: [message]}]`, as Django's.
//! - A title another role holds, compared folded, is 400 [`DUPLICATE`] on
//!   both (W3-ROL-5: Django's create answered 500, its edit "Database
//!   integrity error").
//! - A system role ([`crate::system`]) keeps its title and is never deleted,
//!   and no role takes a system title (W3-ROL-20). Any other role is deleted
//!   only while no link and no capability grant uses it (W3-ROL-4: Django
//!   cascaded them away).
//! - An unknown id is 400 [`NOT_FOUND`] (W3-ROL-2: a 500 on Django).
//! - An edit that would make a role which grants something (a `role_grant`
//!   row or a capability grant) one every learner holds is 400
//!   [`GRANTING_MARKER`] (W3-ROL-28).
//! - Every change writes an audit row in its transaction (W3-ROL-23). After
//!   the commit a rename clears its holders' cached roles in one round trip
//!   (W3-ROL-15) and the capability grants, which name roles by title, and
//!   Discord hears of a create, a rename or a delete with the saved title
//!   (W3-ROL-5: Django sent the raw body title, and an edit message even when
//!   the title had not changed).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, CharSpec, Errors, boolean_field};
use platform::in_use::{self, Use};
use platform::permission::Permission;
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::row::{self, Row, SELECT};
use crate::{RolesState, system};

/// An unknown role id.
pub const NOT_FOUND: &str = "Role not found.";
/// A title another role holds (folded).
pub const DUPLICATE: &str = "A role with this title already exists.";
/// `DELETE` done.
pub const DELETED: &str = "Role deleted successfully";

/// What still uses a role.
pub const USES: [Use; 2] = [
    Use { label: "role links", table: "user_role_link", column: "role_id" },
    Use { label: "capability grants", table: "dynamic_role", column: "role" },
];

const TITLE: CharSpec = CharSpec::text(75);
const DESCRIPTION: CharSpec = CharSpec::optional(300);

/// A validated body; `None` keeps the stored value.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Input {
    /// `title`, trimmed.
    pub title: Option<String>,
    /// `description`: `Some(None)` sets it to null.
    pub description: Option<Option<String>>,
    /// `is_execom_role`.
    pub execom: Option<bool>,
}

/// The serializer's checks, errors in its field order. `creating` requires
/// the title.
///
/// ```
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// let input = roles::write::read(&body(json!({"title": " A ", "description": null, "created_by": "x"})), true).unwrap();
/// assert_eq!((input.title.as_deref(), input.description, input.execom), (Some("A"), Some(None), None));
/// assert!(roles::write::read(&body(json!({"description": "d"})), true).is_err());
/// assert!(roles::write::read(&body(json!({"description": "d"})), false).is_ok());
/// assert!(roles::write::read(&body(json!({"is_execom_role": "maybe"})), false).is_err());
/// ```
///
/// # Errors
/// The field errors as `general: [{field: [message]}]`.
pub fn read(body: &Body, creating: bool) -> ApiResult<Input> {
    if let Some(errors) = body.shape_errors() {
        return Err(errors.into_general_error());
    }
    let mut errors = Errors::default();
    let mut input = Input::default();
    match body.char("title", &TITLE, creating) {
        Ok(title) => input.title = title,
        Err(message) => errors.add("title", message),
    }
    if body.get("description").is_some() {
        match body.char("description", &DESCRIPTION, false) {
            Ok(description) => input.description = Some(description),
            Err(message) => errors.add("description", message),
        }
    }
    if let Some(v) = body.get("is_execom_role") {
        match boolean_field(v, false) {
            Ok(execom) => input.execom = execom,
            Err(message) => errors.add("is_execom_role", message),
        }
    }
    if errors.is_empty() { Ok(input) } else { Err(errors.into_general_error()) }
}

/// The refusal of `title` for a role, `id` when it is an edit: a system
/// title, or one another role holds.
///
/// # Errors
/// The refusal, or a failed query.
pub async fn refuse_title(conn: &mut MySqlConnection, title: &str, id: &str) -> ApiResult<()> {
    if system::is_reserved(conn, title).await? {
        return Err(ApiError::bad(system::taken(title)));
    }
    let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM role WHERE title = ? AND id <> ?)")
        .bind(title)
        .bind(id)
        .fetch_one(conn)
        .await?;
    if taken { Err(ApiError::bad(DUPLICATE)) } else { Ok(()) }
}

/// A role that grants something made one every learner holds.
pub const GRANTING_MARKER: &str = "A role that grants permissions can't become an interest group's member role.";

/// 400 [`GRANTING_MARKER`] when role `id`, once its title, execom flag and
/// description are as given, would be a learner role
/// ([`platform::capability::is_learner_role`]) while a `role_grant` row or a
/// capability grant names it (W3-ROL-28).
///
/// # Errors
/// The refusal, or a failed query.
pub async fn refuse_granting_marker(
    conn: &mut MySqlConnection,
    id: &str,
    (title, execom, description): (&str, bool, Option<&str>),
) -> ApiResult<()> {
    if !platform::capability::is_learner_role(title, execom, description) {
        return Ok(());
    }
    let grants: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM role_grant WHERE role_id = ?) OR EXISTS (SELECT 1 FROM dynamic_role WHERE role = ?)",
    )
    .bind(id)
    .bind(id)
    .fetch_one(conn)
    .await?;
    if grants { Err(ApiError::bad(GRANTING_MARKER)) } else { Ok(()) }
}

/// A unique-key refusal (two writes of one title at once) as [`DUPLICATE`].
pub fn unique(e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => ApiError::bad(DUPLICATE),
        _ => e.into(),
    }
}

/// The audited fields of a role.
///
/// ```
/// assert_eq!(roles::write::audited("T", None, true), serde_json::json!({"title": "T", "description": null, "is_execom_role": true}));
/// ```
pub fn audited(title: &str, description: Option<&str>, execom: bool) -> Value {
    json!({"title": title, "description": description, "is_execom_role": execom})
}

/// The role row `id`, locked: `(id, title, description, is_execom_role)`.
async fn lock(conn: &mut MySqlConnection, id: &str) -> ApiResult<(String, String, Option<String>, bool)> {
    let row = sqlx::query_as("SELECT id, title, description, is_execom_role FROM role WHERE id = ? FOR UPDATE")
        .bind(id)
        .fetch_optional(conn)
        .await?;
    row.ok_or_else(|| ApiError::bad(NOT_FOUND))
}

/// `POST dashboard/roles/`.
pub async fn create(
    State(st): State<RolesState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let input = read(&Body::parse(&headers, &bytes)?, true)?;
    let title = input.title.unwrap_or_default();
    let description = input.description.flatten();
    let execom = input.execom.unwrap_or(false);
    let mut tx = st.core.pool.begin().await?;
    refuse_title(&mut tx, &title, "").await?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at, is_execom_role)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&title)
    .bind(&description)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .bind(execom)
    .execute(&mut *tx)
    .await
    .map_err(unique)?;
    let entry = Entry {
        action: Action::RoleCreate,
        actor_id: user.id(),
        subject_id: None,
        ig_id: None,
        entity_name: "role",
        entity_id: &id,
        old_data: None,
        new_data: Some(audited(&title, description.as_deref(), execom)),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    let name = platform::db::full_name(&mut *tx, user.id()).await?.unwrap_or_default();
    tx.commit().await?;
    st.core.webhooks.general_update("role", "create", &[&title]);
    let row = Row {
        id,
        updated_by: name.clone(),
        created_by: name,
        title,
        description,
        updated_at: now,
        created_at: now,
        is_execom_role: execom,
    };
    Ok(envelope::ok(&json!({"data": row.json(0)})))
}

/// `PATCH dashboard/roles/{roles_id}/`.
pub async fn patch(
    State(st): State<RolesState>,
    user: AuthUser,
    Path(roles_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let mut tx = st.core.pool.begin().await?;
    // Django looked the role up before it read the body.
    let (id, old_title, old_description, old_execom) = lock(&mut tx, &roles_id).await?;
    let input = read(&Body::parse(&headers, &bytes)?, false)?;
    let renamed = input.title.filter(|t| *t != old_title);
    if let Some(new) = &renamed {
        if system::is_reserved(&mut tx, &old_title).await? {
            return Err(ApiError::bad(system::no_rename(&old_title)));
        }
        refuse_title(&mut tx, new, &id).await?;
    }
    let title = renamed.clone().unwrap_or_else(|| old_title.clone());
    let description = input.description.unwrap_or_else(|| old_description.clone());
    let execom = input.execom.unwrap_or(old_execom);
    refuse_granting_marker(&mut tx, &id, (&title, execom, description.as_deref())).await?;
    let now = now_micros();
    sqlx::query(
        "UPDATE role SET title = ?, description = ?, is_execom_role = ?, updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&title)
    .bind(&description)
    .bind(execom)
    .bind(user.id())
    .bind(now)
    .bind(&id)
    .execute(&mut *tx)
    .await
    .map_err(unique)?;
    let old = audited(&old_title, old_description.as_deref(), old_execom);
    let new = audited(&title, description.as_deref(), execom);
    if old != new {
        let entry = Entry {
            action: Action::RoleUpdate,
            actor_id: user.id(),
            subject_id: None,
            ig_id: None,
            entity_name: "role",
            entity_id: &id,
            old_data: Some(old),
            new_data: Some(new),
            remarks: None,
        };
        audit::record(&mut tx, entry).await?;
    }
    let holders: Vec<String> = match renamed {
        Some(_) => {
            sqlx::query_scalar("SELECT DISTINCT user_id FROM user_role_link WHERE role_id = ?")
                .bind(&id)
                .fetch_all(&mut *tx)
                .await?
        }
        None => Vec::new(),
    };
    let mut row: Row =
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE r.id = ?"))).bind(&id).fetch_one(&mut *tx).await?;
    let members = row::members(&mut *tx, &[&id]).await?.get(&id).copied().unwrap_or(0);
    tx.commit().await?;
    if renamed.is_some() {
        self::renamed(&st.core, &holders, &title, &old_title).await;
    }
    // Django's answer shows the saved instance: the edit time to the microsecond.
    row.updated_at = now;
    Ok(envelope::ok(&json!({"data": row.json(members)})))
}

/// After a rename commits: the holders' cached roles go here and in
/// Django (W3-ROL-15), the capability grants, which name roles by title, are
/// read again, and Discord hears the new title beside the old.
pub async fn renamed(core: &platform::Core, holders: &[String], title: &str, old_title: &str) {
    core.permissions.invalidate_many(holders).await;
    core.permissions.capabilities().invalidate().await;
    core.webhooks.general_update("role", "edit", &[title, old_title]);
}

/// `DELETE dashboard/roles/{roles_id}/`.
pub async fn delete(State(st): State<RolesState>, user: AuthUser, Path(roles_id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let mut tx = st.core.pool.begin().await?;
    // The row lock makes a new link or grant of the role wait for the delete.
    let (id, title, description, execom) = lock(&mut tx, &roles_id).await?;
    if system::is_reserved(&mut tx, &title).await? {
        return Err(ApiError::bad(system::no_delete(&title)));
    }
    let counts = in_use::count(&mut tx, &USES, &id).await?;
    if let Some(text) = in_use::refusal("role", &counts) {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM role WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    let entry = Entry {
        action: Action::RoleDelete,
        actor_id: user.id(),
        subject_id: None,
        ig_id: None,
        entity_name: "role",
        entity_id: &id,
        old_data: Some(audited(&title, description.as_deref(), execom)),
        new_data: None,
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    st.core.webhooks.general_update("role", "delete", &[&title]);
    Ok(envelope::ok_message(DELETED))
}
