//! The invitee's side: `GET invite/status/` (their pending invitations),
//! `GET invite/status/{link_id}/` (one of them), and `POST` on both paths
//! to accept or refuse one (`CircleInviteStatusAPI`, views:1575-1640;
//! `CircleInviteStatusSerializer`, ser:779-801).
//!
//! What changed:
//! - `GET invite/status/{link_id}/` answers the caller's own pending
//!   invitation as one row, else 400 "Invitation not found" (W4-LC-1: it
//!   always failed with a 500, and the dashboard's invite page calls it);
//! - accepting never makes a lead (W4-LC-19, A-Q4), and is refused for a
//!   user who is a member already (W4-LC-5);
//! - `created_at` is when the invitation was sent (W4-LC-7).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::time::drf_datetime;
use serde::Serialize;
use sqlx::MySqlPool;

use super::join::{ALREADY_MEMBER, BAD_ACTION, LINK_REQUIRED, action};
use super::links::{self, Pair};
use crate::CirclesState;
use crate::access;
use crate::people::{self, given};

/// The caller's invitations read.
pub const FETCHED: &str = "Invitations fetched successfully";
/// One invitation read.
pub const ONE_FETCHED: &str = "Invitation fetched successfully";
/// No such invitation of the caller's.
pub const NOT_FOUND: &str = "Invitation not found";
/// An invitation answered already.
pub const ANSWERED: &str = "This invitation has already been responded to";
/// An invitation accepted.
pub const ACCEPTED: &str = "Invitation accepted successfully";
/// An invitation refused.
pub const REJECTED: &str = "Invitation rejected successfully";

#[derive(sqlx::FromRow)]
struct Row {
    link_id: String,
    circle_id: String,
    circle_title: String,
    ig: String,
    is_lead_invite: Option<bool>,
    inviter_id: Option<String>,
    inviter_name: Option<String>,
    created_at: NaiveDateTime,
}

#[derive(Serialize)]
struct Inviter {
    user_id: String,
    full_name: Option<String>,
    profile_pic: Option<String>,
}

#[derive(Serialize)]
struct Invitation {
    link_id: String,
    circle_id: String,
    circle_title: String,
    ig: String,
    is_lead_invite: Option<bool>,
    invited_by: Option<Inviter>,
    created_at: String,
}

/// The caller's pending invitations, oldest first; only `link` when given.
async fn pending(st: &CirclesState, user: &str, link: Option<&str>) -> sqlx::Result<Vec<Invitation>> {
    let one = if link.is_some() { " AND l.id = ?" } else { "" };
    let sql = format!(
        "SELECT l.id AS link_id, l.circle_id, lc.title AS circle_title, ig.name AS ig, l.lead AS is_lead_invite, \
         inv.id AS inviter_id, inv.full_name AS inviter_name, l.created_at FROM user_circle_link l \
         JOIN learning_circle lc ON lc.id = l.circle_id JOIN interest_group ig ON ig.id = lc.ig_id \
         LEFT JOIN `user` inv ON inv.id = l.invited_by \
         WHERE l.user_id = ? AND l.is_invited = 1 AND l.accepted IS NULL{one} ORDER BY l.created_at, l.id"
    );
    let q = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user);
    let q = match link {
        Some(link) => q.bind(link),
        None => q,
    };
    let rows: Vec<Row> = q.fetch_all(&st.core.pool).await?;
    let ids: Vec<String> = rows.iter().filter_map(|r| r.inviter_id.clone()).collect();
    let pictures = people::pictures(&st.core, &ids).await;
    Ok(rows
        .into_iter()
        .map(|r| Invitation {
            invited_by: r.inviter_id.map(|id| Inviter {
                profile_pic: pictures.get(&id).cloned().flatten(),
                user_id: id,
                full_name: r.inviter_name,
            }),
            link_id: r.link_id,
            circle_id: r.circle_id,
            circle_title: r.circle_title,
            ig: r.ig,
            is_lead_invite: r.is_lead_invite,
            created_at: drf_datetime(r.created_at),
        })
        .collect())
}

/// `GET invite/status/`.
pub async fn mine(State(st): State<CirclesState>, user: AuthUser) -> ApiResult<Response> {
    let all = pending(&st, user.id(), None).await?;
    Ok(envelope::ok_with(&Message::general(FETCHED), &all))
}

/// `GET invite/status/{link_id}/`.
pub async fn one(State(st): State<CirclesState>, user: AuthUser, Path(link_id): Path<String>) -> ApiResult<Response> {
    let found = pending(&st, user.id(), Some(&link_id)).await?.into_iter().next();
    let found = found.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    Ok(envelope::ok_with(&Message::general(ONE_FETCHED), &found))
}

/// `POST invite/status/` with `link_id` and `action`.
pub async fn answer(
    State(st): State<CirclesState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let link_id = match given(&body, "link_id") {
        Ok(Some(id)) => id,
        Ok(None) => return Err(ApiError::bad(LINK_REQUIRED)),
        Err(()) => return Err(ApiError::bad(NOT_FOUND)),
    };
    respond(&st.core.pool, user.id(), &link_id, &body).await
}

/// `POST invite/status/{link_id}/` with `action` (the path's id wins).
pub async fn answer_link(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(link_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    respond(&st.core.pool, user.id(), &link_id, &body).await
}

/// Accepts or refuses the caller's invitation `link_id`, under the locks
/// of the caller and its circle.
async fn respond(pool: &MySqlPool, me: &str, link_id: &str, body: &Body) -> ApiResult<Response> {
    let sql = "SELECT circle_id FROM user_circle_link WHERE id = ? AND user_id = ? AND is_invited = 1";
    let circle: Option<String> = sqlx::query_scalar(sql).bind(link_id).bind(me).fetch_optional(pool).await?;
    let circle = circle.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let mut tx = access::begin(pool, me).await?;
    access::locked_circle(&mut tx, &circle).await?;
    let sql = "SELECT accepted FROM user_circle_link WHERE id = ? AND user_id = ? AND is_invited = 1 FOR UPDATE";
    let accepted: Option<Option<bool>> =
        sqlx::query_scalar(sql).bind(link_id).bind(me).fetch_optional(&mut *tx).await?;
    match accepted {
        None => return Err(ApiError::bad(NOT_FOUND)),
        Some(Some(_)) => return Err(ApiError::bad(ANSWERED)),
        Some(None) => {}
    }
    let accept = action(body.get("action")).ok_or_else(|| ApiError::bad(BAD_ACTION))?;
    if accept && matches!(Pair::of(&links::of_pair(&mut tx, &circle, me).await?), Pair::Member(_)) {
        return Err(ApiError::bad(ALREADY_MEMBER));
    }
    links::answer(&mut tx, link_id, accept).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(if accept { ACCEPTED } else { REJECTED }))
}
