//! `POST notification/broadcast/create/` and
//! `PATCH notification/broadcast/update/id/{id}/`: a global announcement
//! written from the team tools, and an edit of one.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, Errors};
use platform::time::now_micros;
use serde_json::{Map, Value};

use super::audit::{ENTITY, Spec, record};
use super::fields::content;
use super::rows::{BroadcastRow, Names};
use super::{lock_team_row, require};
use crate::NotifyState;

/// A request body, or the serializer's shape error.
pub(super) fn parse_body(headers: &HeaderMap, bytes: &[u8]) -> Result<Body, ApiError> {
    let body = Body::parse(headers, bytes)?;
    match body.shape_errors() {
        Some(errors) => Err(errors.into_general_error()),
        None => Ok(body),
    }
}

/// The active user's name; `None` for no such user or a suspended one.
pub(super) async fn active_name(
    conn: &mut sqlx::MySqlConnection,
    user_id: &str,
) -> sqlx::Result<Option<Option<String>>> {
    sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ? AND suspended_at IS NULL AND suspended_by IS NULL")
        .bind(user_id)
        .fetch_optional(conn)
        .await
}

/// A new announcement id: a random uuid in the 32-digit form Django stores.
pub(super) fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// `POST notification/broadcast/create/`: a global announcement with no
/// type, shown to everyone until `expires_at`.
pub async fn create(
    State(st): State<NotifyState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let body = parse_body(&headers, &bytes)?;
    let c = content(&body, false).map_err(Errors::into_general_error)?;
    let roles = st.core.permissions.roles(user.id()).await?;
    let mut tx = st.core.pool.begin().await?;
    let Some(name) = active_name(&mut tx, user.id()).await? else { return Err(ApiError::bad("User not found")) };
    let row = BroadcastRow {
        id: new_id(),
        title: c.title.unwrap_or_default(),
        description: c.description.unwrap_or_default(),
        url: c.url,
        target_type: "global".into(),
        target_id: None,
        notif_type: None,
        created_by: user.id().to_owned(),
        created_by_name: name,
        created_at: now_micros(),
        expires_at: c.expires_at.unwrap_or_default(),
    };
    sqlx::query(
        "INSERT INTO broadcast_notification (id, title, description, url, target_type, target_id, created_by, \
         created_at, expires_at, notif_type, category) VALUES (?, ?, ?, ?, 'global', NULL, ?, ?, ?, NULL, 'SYSTEM')",
    )
    .bind(&row.id)
    .bind(&row.title)
    .bind(&row.description)
    .bind(&row.url)
    .bind(&row.created_by)
    .bind(row.created_at)
    .bind(row.expires_at)
    .execute(&mut *tx)
    .await?;
    let names = Names::default();
    let spec = Spec {
        action: Action::NotifBroadcastCreate,
        actor_id: user.id(),
        roles: &roles,
        new_data: Some(row.snapshot()),
        old_data: None,
        audience_size: None,
        audience_label: Some("Global (All Users)"),
        title: Some(&row.title),
    };
    record(&mut tx, spec, ENTITY, &row.shown_id()).await?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Broadcast notification created successfully."), &row.admin_json(&names)))
}

/// `PATCH notification/broadcast/update/id/{id}/`: changes the fields
/// given. A save that changes nothing leaves no log row.
pub async fn update(
    State(st): State<NotifyState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let roles = st.core.permissions.roles(user.id()).await?;
    let mut tx = st.core.pool.begin().await?;
    let mut row = lock_team_row(&mut tx, &id).await?;
    let body = parse_body(&headers, &bytes)?;
    let c = content(&body, true).map_err(Errors::into_general_error)?;
    let before = row.snapshot();
    let given = apply(&mut row, c);
    let after = row.snapshot();
    let changed: Vec<&str> = given.into_iter().filter(|k| before.get(*k) != after.get(*k)).collect();
    let names = Names::load(&mut tx, std::slice::from_ref(&row)).await?;
    if !changed.is_empty() {
        sqlx::query(
            "UPDATE broadcast_notification SET title = ?, description = ?, url = ?, expires_at = ? WHERE id = ?",
        )
        .bind(&row.title)
        .bind(&row.description)
        .bind(&row.url)
        .bind(row.expires_at)
        .bind(&row.id)
        .execute(&mut *tx)
        .await?;
        let pick =
            |m: &Map<String, Value>| changed.iter().map(|k| ((*k).to_owned(), m[*k].clone())).collect::<Map<_, _>>();
        let label = names.label(&row);
        let spec = Spec {
            action: Action::NotifBroadcastUpdate,
            actor_id: user.id(),
            roles: &roles,
            new_data: Some(pick(&after)),
            old_data: Some(Value::Object(pick(&before))),
            audience_size: None,
            audience_label: label.as_str(),
            title: before["title"].as_str(),
        };
        record(&mut tx, spec, ENTITY, &row.shown_id()).await?;
    }
    tx.commit().await?;
    Ok(ok_with(&Message::general("Broadcast notification updated successfully."), &row.admin_json(&names)))
}

/// Writes the given fields into `row`; returns their names in the
/// serializer's order.
fn apply(row: &mut BroadcastRow, c: super::fields::Content) -> Vec<&'static str> {
    let mut given = Vec::new();
    if let Some(title) = c.title {
        row.title = title;
        given.push("title");
    }
    if let Some(description) = c.description {
        row.description = description;
        given.push("description");
    }
    if c.url_given {
        row.url = c.url;
        given.push("url");
    }
    if let Some(expires_at) = c.expires_at {
        row.expires_at = expires_at;
        given.push("expires_at");
    }
    given
}
