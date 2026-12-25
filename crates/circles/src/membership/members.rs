//! The lead and the roster's changes: `POST transfer-lead/{circle_id}/`
//! (`CircleTransferLeadAPI`, views:1682-1760), `DELETE leave/{circle_id}/`
//! (`CircleLeaveAPI`, :1762-1812) and `DELETE members/remove/{circle_id}/`
//! (`CircleMemberRemoveAPI`, :1816-1900).
//!
//! Each runs under the caller's and the circle's locks and checks the
//! caller's standing again there, as Django did under its row locks. The
//! pair's duplicate accepted links (W4-LC-5) all go when a member leaves
//! or is removed.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use serde_json::json;
use sqlx::{MySql, Transaction};

use crate::CirclesState;
use crate::access::{self, standing};
use crate::people;

/// A transfer by someone who is not a lead.
pub const NOT_LEAD_TRANSFER: &str = "Only the circle lead or creator can transfer leadership";
/// The caller named themselves.
pub const ALREADY_LEAD: &str = "You are already the lead";
/// The target is not a member.
pub const TARGET_NOT_MEMBER: &str = "Target user is not an accepted member of this circle";
/// The target leads already.
pub const TARGET_IS_LEAD: &str = "Target user is already the lead";
/// A transfer done.
pub const TRANSFERRED: &str = "Lead transferred successfully";
/// The creator tried to leave.
pub const CREATOR_STAYS: &str = "The circle creator cannot leave. Delete the circle instead.";
/// A non-member tried to leave.
pub const NOT_MEMBER: &str = "You are not a member of this circle";
/// The lead tried to leave.
pub const LEAD_STAYS: &str = "You are the lead. Transfer leadership before leaving.";
/// Left.
pub const LEFT: &str = "You have left the circle successfully";
/// A removal by someone who is not a lead.
pub const NOT_LEAD_REMOVE: &str = "Only the circle lead or creator can remove members";
/// The caller named themselves.
pub const SELF_REMOVE: &str = "You cannot remove yourself. Use the leave endpoint instead.";
/// The creator named.
pub const CREATOR_REMOVE: &str = "The circle creator cannot be removed";
/// The target is not a member.
pub const USER_NOT_MEMBER: &str = "User is not a member of this circle";
/// The target leads.
pub const LEAD_REMOVE: &str = "Transfer leadership before removing the circle lead";
/// Removed.
pub const REMOVED: &str = "Member removed successfully";

/// `user`'s accepted links to `circle`, locked, oldest first: `(id, lead)`.
async fn accepted(tx: &mut Transaction<'_, MySql>, circle: &str, user: &str) -> sqlx::Result<Vec<(String, bool)>> {
    sqlx::query_as(
        "SELECT id, COALESCE(`lead`, 0) = 1 FROM user_circle_link WHERE circle_id = ? AND user_id = ? AND accepted = 1 \
         ORDER BY created_at, id FOR UPDATE",
    )
    .bind(circle)
    .bind(user)
    .fetch_all(&mut **tx)
    .await
}

/// Deletes `user`'s accepted links to `circle`.
async fn drop_member(tx: &mut Transaction<'_, MySql>, circle: &str, user: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM user_circle_link WHERE circle_id = ? AND user_id = ? AND accepted = 1")
        .bind(circle)
        .bind(user)
        .execute(&mut **tx)
        .await
        .map(drop)
}

/// `POST transfer-lead/{circle_id}/` with `muid`.
pub async fn transfer(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let (pool, me) = (&st.core.pool, user.id());
    let circle = access::circle(pool, &circle_id).await?;
    if !standing(pool, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_TRANSFER));
    }
    let target = people::target(pool, &body).await?;
    if target == me {
        return Err(ApiError::bad(ALREADY_LEAD));
    }
    let mut tx = access::begin(pool, me).await?;
    let circle = access::locked_circle(&mut tx, &circle.id).await?;
    let link = accepted(&mut tx, &circle.id, &target).await?;
    let Some((link, lead)) = link.into_iter().next() else { return Err(ApiError::bad(TARGET_NOT_MEMBER)) };
    if lead {
        return Err(ApiError::bad(TARGET_IS_LEAD));
    }
    if !standing(&mut *tx, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_TRANSFER));
    }
    sqlx::query("UPDATE user_circle_link SET `lead` = 0 WHERE circle_id = ? AND accepted = 1 AND `lead` = 1")
        .bind(&circle.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE user_circle_link SET `lead` = 1 WHERE id = ?").bind(&link).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(TRANSFERRED))
}

/// `DELETE leave/{circle_id}/`.
pub async fn leave(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
) -> ApiResult<Response> {
    let me = user.id();
    let mut tx = access::begin(&st.core.pool, me).await?;
    let circle = access::locked_circle(&mut tx, &circle_id).await?;
    if circle.created_by == me {
        return Err(ApiError::bad(CREATOR_STAYS));
    }
    let links = accepted(&mut tx, &circle.id, me).await?;
    let Some((link, _)) = links.first().cloned() else { return Err(ApiError::bad(NOT_MEMBER)) };
    if links.iter().any(|(_, lead)| *lead) {
        return Err(ApiError::bad(LEAD_STAYS));
    }
    drop_member(&mut tx, &circle.id, me).await?;
    let name = platform::db::full_name(&mut *tx, me).await?.unwrap_or_default();
    let mut out = Outbox::new(&st.core);
    let context = json!({"lc_name": circle.title, "member_name": name});
    let d = Dispatch::new(Kind::LcMemberLeft, Audience::CircleLeads(&circle.id), context)
        .about(&circle.id)
        .occurrence(&link)
        .by(me);
    out.dispatch(&mut tx, &d).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message(LEFT))
}

/// `DELETE members/remove/{circle_id}/` with `muid`.
pub async fn remove(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let (pool, me) = (&st.core.pool, user.id());
    let circle = access::circle(pool, &circle_id).await?;
    if !standing(pool, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_REMOVE));
    }
    let target = people::target(pool, &body).await?;
    if target == me {
        return Err(ApiError::bad(SELF_REMOVE));
    }
    if target == circle.created_by {
        return Err(ApiError::bad(CREATOR_REMOVE));
    }
    let mut tx = access::begin(pool, me).await?;
    let circle = access::locked_circle(&mut tx, &circle.id).await?;
    if !standing(&mut *tx, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_REMOVE));
    }
    let links = accepted(&mut tx, &circle.id, &target).await?;
    let Some((link, _)) = links.first().cloned() else { return Err(ApiError::bad(USER_NOT_MEMBER)) };
    if links.iter().any(|(_, lead)| *lead) {
        return Err(ApiError::bad(LEAD_REMOVE));
    }
    drop_member(&mut tx, &circle.id, &target).await?;
    let mut out = Outbox::new(&st.core);
    let d = Dispatch::new(Kind::LcMemberRemoved, Audience::User(&target), json!({"lc_name": circle.title}))
        .about(&circle.id)
        .occurrence(&link)
        .by(me);
    out.dispatch(&mut tx, &d).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message(REMOVED))
}
