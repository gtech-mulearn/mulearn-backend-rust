//! Creating, editing and deleting a circle: `POST list/` and `create/`
//! (`LearningCircleView.post`, views:166-196), `PUT info/`, `edit/` and
//! `delete/{id}/` (`put`, :202-230) and `DELETE` on the same three
//! (`delete`, :235-250). Edit and delete are the creator's alone (A-Q7).
//!
//! A create writes the circle, the creator's lead link, the creation karma
//! and the campus announcement in one transaction (W4-LC-10: Django
//! awarded the karma after the commit, so a karma failure left a circle
//! and a 500). A delete takes the creation karma back (W4-LC-16, A-Q2),
//! deletes the circle (its links, meetings and attendees go with it, by
//! the foreign keys) and writes a `CIRCLE_DELETE` audit row (A-Q7), in one
//! transaction.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::Outbox;
use notify::write::{Broadcast, Target};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use serde_json::json;

use super::form::{self, Fields};
use crate::CirclesState;
use crate::access::{self, failed, now};
use crate::karma::CREATE;

/// A create done.
pub const CREATED: &str = "Learning Circle created successfully";
/// A create refused, the field errors in `response`.
pub const CREATE_FAILED: &str = "Learning Circle creation failed";
/// An edit done.
pub const UPDATED: &str = "Learning Circle updated successfully";
/// An edit refused, the field errors in `response`.
pub const UPDATE_FAILED: &str = "Learning Circle update failed";
/// An edit by someone other than the creator.
pub const NOT_EDITOR: &str = "You do not have permission to edit this Learning Circle";
/// A delete done.
pub const DELETED: &str = "Learning Circle deleted successfully";
/// A delete by someone other than the creator.
pub const NOT_DELETER: &str = "You do not have permission to delete this Learning Circle";
/// The campus announcement's title.
pub const ANNOUNCED: &str = "New Learning Circle Created";
/// Where the campus announcement leads.
pub const CIRCLES_PAGE: &str = "/dashboard/learning-circle/";

/// The campus announcement's text.
///
/// ```
/// assert_eq!(
///     circles::circles::write::announcement("Rust"),
///     "A new Learning Circle \"Rust\" has been formed in your campus!"
/// );
/// ```
pub fn announcement(title: &str) -> String {
    format!("A new Learning Circle \"{title}\" has been formed in your campus!")
}

/// `POST list/` and `POST create/`.
pub async fn create(
    State(st): State<CirclesState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let f = form::read(&st.core.pool, &body, user.id(), None).await?.map_err(|e| failed(CREATE_FAILED, e))?;
    // A valid create sets all three (they are required).
    let (ig, title, description) =
        (f.ig.unwrap_or_default(), f.title.unwrap_or_default(), f.description.unwrap_or_default());
    let id = uuid::Uuid::new_v4().to_string();
    let at = now();
    let mut tx = access::begin(&st.core.pool, user.id()).await?;
    sqlx::query(
        "INSERT INTO learning_circle (id, title, description, ig_id, org_id, created_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&title)
    .bind(&description)
    .bind(&ig)
    .bind(&f.org)
    .bind(user.id())
    .bind(at)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO user_circle_link (id, user_id, circle_id, `lead`, is_invited, accepted, accepted_at, created_at) \
         VALUES (?, ?, ?, 1, 0, 1, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user.id())
    .bind(&id)
    .bind(at)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new(&st.core);
    tasks::karma::award(&mut tx, Some(&mut out), &CREATE.grant(user.id(), &id), &[user.id()]).await?;
    if let Some(org) = &f.org {
        let text = announcement(&title);
        let b =
            Broadcast { url: Some(CIRCLES_PAGE), ..Broadcast::plain(ANNOUNCED, &text, Target::Campus(org), user.id()) };
        notify::write::broadcast(&mut tx, &b).await?;
    }
    out.commit(tx).await?;
    Ok(envelope::ok_with(&Message::general(CREATED), &json!({"circle_id": id})))
}

/// `PUT info/`, `edit/` and `delete/{circle_id}/`: a partial edit.
pub async fn edit(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let stored = access::circle(&st.core.pool, &circle_id).await?;
    if stored.created_by != user.id() {
        return Err(ApiError::bad(NOT_EDITOR));
    }
    let f = form::read(&st.core.pool, &body, user.id(), Some(&stored)).await?.map_err(|e| failed(UPDATE_FAILED, e))?;
    let mut tx = access::begin(&st.core.pool, user.id()).await?;
    access::locked_circle(&mut tx, &circle_id).await?;
    update(&mut tx, &circle_id, &f).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(UPDATED))
}

/// Writes the fields `f` sets, and `updated_at`.
async fn update(tx: &mut sqlx::Transaction<'_, sqlx::MySql>, id: &str, f: &Fields) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE learning_circle SET ig_id = COALESCE(?, ig_id), org_id = COALESCE(?, org_id), \
         title = COALESCE(?, title), description = COALESCE(?, description), updated_at = ? WHERE id = ?",
    )
    .bind(&f.ig)
    .bind(&f.org)
    .bind(&f.title)
    .bind(&f.description)
    .bind(now())
    .bind(id)
    .execute(&mut **tx)
    .await
    .map(drop)
}

/// `DELETE info/`, `edit/` and `delete/{circle_id}/`.
pub async fn delete(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
) -> ApiResult<Response> {
    let mut tx = access::begin(&st.core.pool, user.id()).await?;
    let circle = access::locked_circle(&mut tx, &circle_id).await?;
    if circle.created_by != user.id() {
        return Err(ApiError::bad(NOT_DELETER));
    }
    let mut out = Outbox::new(&st.core);
    tasks::karma::remove(&mut tx, Some(&mut out), &CREATE.grant(user.id(), &circle.id), &[&circle.created_by]).await?;
    sqlx::query("DELETE FROM learning_circle WHERE id = ?").bind(&circle.id).execute(&mut *tx).await?;
    let entry = Entry {
        action: Action::CircleDelete,
        actor_id: user.id(),
        subject_id: None,
        ig_id: Some(&circle.ig_id),
        entity_name: "learning_circle",
        entity_id: &circle.id,
        old_data: Some(json!({"title": circle.title, "ig_id": circle.ig_id, "org_id": circle.org_id})),
        new_data: None,
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message(DELETED))
}
