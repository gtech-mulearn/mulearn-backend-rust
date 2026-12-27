//! `dashboard/events/manage/{id}/co-owners/…` (`ManageEventCoOwnerAPI`,
//! `ManageEventCoOwnerRemoveAPI`, `manage_views.py`): a manager lists,
//! adds and removes the users who manage an event with its creator. The
//! added or removed user is told; each change is logged as Django logs it,
//! with an `EVENT_UPDATE` audit row.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::Permission;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::collab::{DENIED, audit_change};
use super::history::{self, action};
use super::manage::managed_as;
use super::people;
use crate::EventsState;
use crate::connections::{self, CO_OWNER_COLUMNS, CoOwnerRow};

/// A user's id, name and muID.
async fn person(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<(String, String, String)>> {
    sqlx::query_as("SELECT id, full_name, muid FROM `user` WHERE id = ?").bind(id).fetch_optional(conn).await
}

/// The log details of a co-owner: the name falls back to the id, the muID
/// to `null`, when the user is gone.
///
/// ```
/// use events::dash::owners::details;
/// use serde_json::json;
/// let found = Some(("u".to_owned(), "Asha".to_owned(), "asha@mulearn".to_owned()));
/// assert_eq!(details("u", found.as_ref()), json!({"name": "Asha", "muid": "asha@mulearn", "user_id": "u"}));
/// assert_eq!(details("gone", None), json!({"name": "gone", "muid": null, "user_id": "gone"}));
/// ```
pub fn details(user_id: &str, found: Option<&(String, String, String)>) -> Value {
    json!({
        "name": found.map_or(user_id, |(_, name, _)| name.as_str()),
        "muid": found.map(|(_, _, muid)| muid),
        "user_id": user_id,
    })
}

/// The co-owners as the serializer shows them.
async fn show(core: &platform::Core, rows: &[CoOwnerRow]) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<&str> = rows.iter().flat_map(|c| [c.entity_id.as_str(), c.created_by.as_str()]).collect();
    let users = people::minimal(core, &ids).await?;
    Ok(rows.iter().map(|c| connections::co_owner(c, &users)).collect())
}

/// `GET manage/{id}/co-owners/`, by when they were added.
pub async fn list(State(st): State<EventsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    let (ev, _) = managed_as(core, &mut conn, &user, (&id, true, false), Permission::EventViewAny, DENIED).await?;
    let sql = format!(
        "SELECT {CO_OWNER_COLUMNS} FROM events_connection ec WHERE ec.event_id = ? AND ec.entity_type = 'co_owner'
         ORDER BY ec.created_at, ec.id"
    );
    let rows: Vec<CoOwnerRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&ev.id).fetch_all(&mut *conn).await?;
    drop(conn);
    Ok(envelope::ok_with(&Message::general("Co-owners retrieved."), &show(core, &rows).await?))
}

/// `POST manage/{id}/co-owners/` with `user_id`.
pub async fn add(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let core = &st.core;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = core.pool.begin().await?;
    let (ev, _) = managed_as(core, &mut tx, &user, (&id, true, true), Permission::EventManageAny, DENIED).await?;
    let Some(wanted) = body.get("user_id").filter(|v| platform::py::truthy(v)).map(platform::py::to_str) else {
        return Err(ApiError::bad("user_id is required."));
    };
    let found = person(&mut tx, &wanted).await?.ok_or_else(|| ApiError::bad("User not found."))?;
    let target = found.0.clone();
    if target == ev.created_by {
        return Err(ApiError::bad("The event creator is already the owner."));
    }
    let (conn_id, now) = (uuid::Uuid::new_v4().to_string(), platform::time::now_micros());
    let inserted = sqlx::query(
        "INSERT INTO events_connection (id, event_id, entity_type, entity_id, created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, 'co_owner', ?, ?, ?, ?, ?)",
    )
    .bind(&conn_id)
    .bind(&ev.id)
    .bind(&target)
    .bind(user.id())
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await;
    connections::inserted(inserted, "User is already a co-owner.")?;
    history::write(&mut tx, &ev.id, user.id(), action::CO_OWNER_ADDED, None, Some(details(&target, Some(&found))))
        .await?;
    let new = json!({ "event_id": ev.id, "co_owner": target });
    audit_change(&mut tx, user.id(), &ev, &conn_id, None, Some(new)).await?;
    let mut out = Outbox::new(core);
    let d = Dispatch::new(Kind::EventCoOwnerAdded, Audience::User(&target), json!({ "event_title": ev.title }));
    out.dispatch(&mut tx, &d.about(&ev.id).occurrence(&conn_id).by(user.id())).await?;
    out.commit(tx).await?;
    let row = CoOwnerRow { id: conn_id, entity_id: target, created_by: user.id().to_owned(), created_at: now };
    let shown = show(core, std::slice::from_ref(&row)).await?.pop().unwrap_or(Value::Null);
    Ok(envelope::ok_with(&Message::general("Co-owner added."), &shown))
}

/// `DELETE manage/{id}/co-owners/{co_owner_id}/`.
pub async fn remove(
    State(st): State<EventsState>,
    user: AuthUser,
    Path((id, co_owner_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let core = &st.core;
    let mut tx = core.pool.begin().await?;
    let (ev, _) = managed_as(core, &mut tx, &user, (&id, true, true), Permission::EventManageAny, DENIED).await?;
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT id, entity_id FROM events_connection WHERE id = ? AND event_id = ? AND entity_type = 'co_owner' FOR UPDATE",
    )
    .bind(&co_owner_id)
    .bind(&ev.id)
    .fetch_optional(&mut *tx)
    .await?;
    let (conn_id, removed) = row.ok_or_else(|| ApiError::bad("Co-owner record not found."))?;
    let found = person(&mut tx, &removed).await?;
    sqlx::query("DELETE FROM events_connection WHERE id = ?").bind(&conn_id).execute(&mut *tx).await?;
    history::write(&mut tx, &ev.id, user.id(), action::CO_OWNER_REMOVED, None, Some(details(&removed, found.as_ref())))
        .await?;
    let old = json!({ "event_id": ev.id, "co_owner": removed });
    audit_change(&mut tx, user.id(), &ev, &conn_id, Some(old), None).await?;
    let mut out = Outbox::new(core);
    let d = Dispatch::new(Kind::EventCoOwnerRemoved, Audience::User(&removed), json!({ "event_title": ev.title }));
    out.dispatch(&mut tx, &d.about(&ev.id).occurrence(&conn_id).by(user.id())).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message("Co-owner removed."))
}
