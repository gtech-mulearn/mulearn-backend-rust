//! Affiliation create, edit and delete, shared by both route sets
//! ([`super::Set`]):
//!
//! - `POST dashboard/affiliation/`, `POST .../institutes/org/affiliation/show/`
//!   and `create/`: field errors as `general: [{field: [message]}]`.
//! - `PUT dashboard/affiliation/{affiliation_id}/`, `PUT .../edit/{id}/` and
//!   `.../delete/{id}/`: field errors spread into `message`, as Django's
//!   `message=serializer.errors`.
//! - `DELETE` on the same three paths.
//!
//! A create or edit first locks every affiliation row, in id order: the
//! table has no unique index on the title, so two writes of one title must
//! not both pass the check. The table is small and its writes are rare.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors};
use platform::in_use::{self, Use};
use platform::permission::Permission;
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlConnection;

use super::{Set, TAKEN, UNKNOWN, deleted, edited};
use crate::OrgsState;

/// What still uses an affiliation.
pub const USES: [Use; 1] = [Use { label: "organisations", table: "organization", column: "affiliation_id" }];

/// The `title` column.
const TITLE: CharSpec = CharSpec::text(75);

/// The audit rows' table.
const ENTITY: &str = "org_affiliation";

/// Locks every affiliation row, in id order.
async fn lock_all(conn: &mut MySqlConnection) -> sqlx::Result<()> {
    sqlx::query("SELECT id FROM org_affiliation ORDER BY id FOR UPDATE").execute(conn).await.map(|_| ())
}

/// The body's title, or the serializer's errors. `editing` is the edited
/// row, which may keep its own title.
async fn title(conn: &mut MySqlConnection, body: &Body, editing: &str) -> ApiResult<Result<String, Errors>> {
    if let Some(errors) = body.shape_errors() {
        return Ok(Err(errors));
    }
    let mut errors = Errors::default();
    let title = match body.char("title", &TITLE, true) {
        Ok(title) => title.unwrap_or_default(),
        Err(message) => {
            errors.add("title", message);
            return Ok(Err(errors));
        }
    };
    let taken: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM org_affiliation WHERE title = ? AND id <> ?)")
        .bind(&title)
        .bind(editing)
        .fetch_one(conn)
        .await?;
    if taken {
        errors.add("title", TAKEN);
        return Ok(Err(errors));
    }
    Ok(Ok(title))
}

/// One audit row about affiliation `id`.
async fn record(
    conn: &mut MySqlConnection,
    action: Action,
    user: &AuthUser,
    id: &str,
    old: Option<&str>,
    new: Option<&str>,
) -> sqlx::Result<()> {
    let entry = Entry {
        action,
        actor_id: user.id(),
        subject_id: None,
        ig_id: None,
        entity_name: ENTITY,
        entity_id: id,
        old_data: old.map(|t| json!({"title": t})),
        new_data: new.map(|t| json!({"title": t})),
        remarks: None,
    };
    audit::record(conn, entry).await.map(|_| ())
}

/// A create on route set `set`.
pub async fn create(
    st: &OrgsState,
    user: &AuthUser,
    set: Set,
    headers: &HeaderMap,
    bytes: &[u8],
) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::OrgManage).await?;
    let body = Body::parse(headers, bytes)?;
    let mut tx = st.core.pool.begin().await?;
    lock_all(&mut tx).await?;
    let title = title(&mut tx, &body, "").await?.map_err(Errors::into_general_error)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO org_affiliation (id, title, updated_by, updated_at, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&title)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    record(&mut tx, Action::OrgCreate, user, &id, None, Some(&title)).await?;
    tx.commit().await?;
    Ok(envelope::ok_with(&Message::general(set.created(&title)), &set.created_response(&title)))
}

/// An edit on route set `set`.
pub async fn edit(
    st: &OrgsState,
    user: &AuthUser,
    set: Set,
    affiliation_id: &str,
    headers: &HeaderMap,
    bytes: &[u8],
) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::OrgManage).await?;
    let mut tx = st.core.pool.begin().await?;
    lock_all(&mut tx).await?;
    let row: Option<(String, String)> = sqlx::query_as("SELECT id, title FROM org_affiliation WHERE id = ?")
        .bind(affiliation_id)
        .fetch_optional(&mut *tx)
        .await?;
    let (id, old) = row.ok_or_else(|| ApiError::bad(set.unknown_edit()))?;
    // Django found the row before it read the body.
    let body = Body::parse(headers, bytes)?;
    let title = title(&mut tx, &body, &id).await?.map_err(Errors::into_message_error)?;
    sqlx::query("UPDATE org_affiliation SET title = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&title)
        .bind(user.id())
        .bind(now_micros())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    if title != old {
        record(&mut tx, Action::OrgUpdate, user, &id, Some(&old), Some(&title)).await?;
    }
    tx.commit().await?;
    Ok(envelope::ok_message(edited(&title)))
}

/// A delete, the same on both route sets.
pub async fn remove(st: &OrgsState, user: &AuthUser, affiliation_id: &str) -> ApiResult<Response> {
    st.core.permissions.require(user, Permission::OrgManage).await?;
    let mut tx = st.core.pool.begin().await?;
    // The row lock makes a new organisation of this affiliation wait for the delete.
    let row: Option<(String, String)> = sqlx::query_as("SELECT id, title FROM org_affiliation WHERE id = ? FOR UPDATE")
        .bind(affiliation_id)
        .fetch_optional(&mut *tx)
        .await?;
    let (id, title) = row.ok_or_else(|| ApiError::bad(UNKNOWN))?;
    let counts = in_use::count(&mut tx, &USES, &id).await?;
    if let Some(text) = in_use::refusal("affiliation", &counts) {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM org_affiliation WHERE id = ?").bind(&id).execute(&mut *tx).await?;
    record(&mut tx, Action::OrgDelete, user, &id, Some(&title), None).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(deleted(&title)))
}

/// `POST dashboard/affiliation/`.
pub async fn dashboard_create(
    State(st): State<OrgsState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    create(&st, &user, Set::Dashboard, &headers, &body).await
}

/// `POST .../institutes/org/affiliation/show/` and `create/`.
pub async fn org_create(
    State(st): State<OrgsState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    create(&st, &user, Set::Organisation, &headers, &body).await
}

/// `PUT dashboard/affiliation/{affiliation_id}/`.
pub async fn dashboard_edit(
    State(st): State<OrgsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    edit(&st, &user, Set::Dashboard, &id, &headers, &body).await
}

/// `PUT .../institutes/org/affiliation/edit/{id}/` and `delete/{id}/`.
pub async fn org_edit(
    State(st): State<OrgsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    edit(&st, &user, Set::Organisation, &id, &headers, &body).await
}

/// `DELETE dashboard/affiliation/{affiliation_id}/`, `.../edit/{id}/` and
/// `.../delete/{id}/`.
pub async fn delete(State(st): State<OrgsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    remove(&st, &user, &id).await
}
