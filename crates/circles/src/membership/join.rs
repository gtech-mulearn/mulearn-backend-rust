//! `join/{circle_id}/` (`CircleJoinAPI`, views:1274-1440): a user asks to
//! join (POST), a lead lists the requests (GET) and answers one (PATCH).
//!
//! What changed:
//! - a user whose request or invitation was refused may ask again; the
//!   refused link is replaced by a new request and the leads hear of it
//!   again (W4-LC-6, owner decision A-Q6);
//! - PATCH may refuse an invitation (the dashboard's "revoke") but never
//!   accept one on the invitee's behalf (W4-LC-19, A-Q4), and accepting an
//!   invitation here never makes a lead;
//! - the pair's links are read under the circle's lock, so two clicks make
//!   one request (W4-LC-5); a request's `requested_at` is when it was made
//!   (W4-LC-7).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::json;

use super::links::{self, Pair};
use crate::CirclesState;
use crate::access::{self, standing};
use crate::people::{self, given};

/// The creator asked to join.
pub const IS_CREATOR: &str = "You are the creator of this circle";
/// A member asked to join.
pub const ALREADY_MEMBER: &str = "You are already a member of this circle";
/// A pending invitation accepted by asking to join.
pub const INVITE_ACCEPTED: &str = "Invitation accepted. You have joined the circle.";
/// A second request.
pub const ALREADY_ASKED: &str = "Join request already sent. Waiting for lead approval.";
/// A request made.
pub const ASKED: &str = "Join request sent. Waiting for lead approval.";
/// The requests, read by someone who is not a lead.
pub const NOT_LEAD_VIEW: &str = "Only the circle lead or creator can view join requests";
/// The requests read.
pub const PENDING_FETCHED: &str = "Pending join requests fetched successfully";
/// An answer by someone who is not a lead.
pub const NOT_LEAD_MANAGE: &str = "Only the circle lead or creator can manage join requests";
/// No `link_id`.
pub const LINK_REQUIRED: &str = "link_id is required";
/// No such link waiting for an answer.
pub const NO_PENDING: &str = "Pending request not found";
/// An `action` other than accept or reject.
pub const BAD_ACTION: &str = "Invalid action. Must be 'accept' or 'reject'";
/// A request accepted.
pub const ACCEPTED: &str = "Join request accepted. User is now a member.";
/// A request refused.
pub const REJECTED: &str = "Join request rejected.";
/// A lead tried to accept an invitation for the invitee (W4-LC-19).
pub const NOT_THEIRS: &str = "Only the invited user can accept an invitation";
/// The user to accept is a member through another link.
pub const USER_ALREADY_MEMBER: &str = "User is already a member of this circle";

/// `accept` → true, `reject` → false, anything else → none.
///
/// ```
/// use circles::membership::join::action;
/// use serde_json::json;
/// assert_eq!(action(Some(&json!("accept"))), Some(true));
/// assert_eq!(action(Some(&json!("reject"))), Some(false));
/// assert_eq!(action(Some(&json!("Accept"))), None);
/// assert_eq!(action(None), None);
/// ```
pub fn action(value: Option<&serde_json::Value>) -> Option<bool> {
    match value.and_then(serde_json::Value::as_str) {
        Some("accept") => Some(true),
        Some("reject") => Some(false),
        _ => None,
    }
}

/// `POST join/{circle_id}/`.
pub async fn request(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
) -> ApiResult<Response> {
    let me = user.id();
    let mut tx = access::begin(&st.core.pool, me).await?;
    let circle = access::locked_circle(&mut tx, &circle_id).await?;
    if circle.created_by == me {
        return Err(ApiError::bad(IS_CREATOR));
    }
    match Pair::of(&links::of_pair(&mut tx, &circle.id, me).await?) {
        Pair::Member(_) => Err(ApiError::bad(ALREADY_MEMBER)),
        Pair::Requested(_) => Err(ApiError::bad(ALREADY_ASKED)),
        Pair::Invited(link) => {
            links::answer(&mut tx, &link.id, true).await?;
            tx.commit().await?;
            Ok(envelope::ok_message(INVITE_ACCEPTED))
        }
        Pair::Outside => {
            let link = links::add_pending(&mut tx, &circle.id, me, None).await?;
            let name = platform::db::full_name(&mut *tx, me).await?.unwrap_or_default();
            let mut out = Outbox::new(&st.core);
            let context = json!({"lc_name": circle.title, "requester_name": name});
            let d = Dispatch::new(Kind::LcJoinRequest, Audience::CircleLeads(&circle.id), context)
                .about(&circle.id)
                .occurrence(&link)
                .by(me);
            out.dispatch(&mut tx, &d).await?;
            out.commit(tx).await?;
            Ok(envelope::ok_message(ASKED))
        }
    }
}

#[derive(sqlx::FromRow)]
struct Request {
    link_id: String,
    user_id: String,
    full_name: String,
    muid: String,
    requested_at: NaiveDateTime,
}

#[derive(Serialize)]
struct Shown {
    link_id: String,
    user_id: String,
    full_name: String,
    profile_pic: Option<String>,
    muid: String,
    requested_at: String,
}

/// `GET join/{circle_id}/`: the requests waiting, oldest first, from
/// active accounts.
pub async fn pending(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let circle = access::circle(pool, &circle_id).await?;
    if !standing(pool, &circle, user.id()).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_VIEW));
    }
    let sql = concat!(
        "SELECT l.id AS link_id, u.id AS user_id, u.full_name, u.muid, l.created_at AS requested_at ",
        "FROM user_circle_link l JOIN `user` u ON u.id = l.user_id ",
        "WHERE l.circle_id = ? AND l.is_invited = 0 AND l.accepted IS NULL AND ",
        platform::active_user!(),
        " ORDER BY l.created_at, l.id"
    );
    let rows: Vec<Request> = sqlx::query_as(sql).bind(&circle.id).fetch_all(pool).await?;
    let ids: Vec<String> = rows.iter().map(|r| r.user_id.clone()).collect();
    let pictures = people::pictures(&st.core, &ids).await;
    let shown: Vec<Shown> = rows
        .into_iter()
        .map(|r| Shown {
            profile_pic: pictures.get(&r.user_id).cloned().flatten(),
            link_id: r.link_id,
            user_id: r.user_id,
            full_name: r.full_name,
            muid: r.muid,
            requested_at: drf_datetime(r.requested_at),
        })
        .collect();
    Ok(envelope::ok_with(&Message::general(PENDING_FETCHED), &shown))
}

/// `PATCH join/{circle_id}/` with `link_id` and `action`.
pub async fn answer(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let me = user.id();
    let mut tx = access::begin(&st.core.pool, me).await?;
    let circle = access::locked_circle(&mut tx, &circle_id).await?;
    if !standing(&mut *tx, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_MANAGE));
    }
    let link_id = match given(&body, "link_id") {
        Ok(Some(id)) => id,
        Ok(None) => return Err(ApiError::bad(LINK_REQUIRED)),
        Err(()) => return Err(ApiError::bad(NO_PENDING)),
    };
    let found: Option<(String, bool)> = sqlx::query_as(
        "SELECT user_id, COALESCE(is_invited, 0) = 1 FROM user_circle_link \
         WHERE id = ? AND circle_id = ? AND accepted IS NULL FOR UPDATE",
    )
    .bind(&link_id)
    .bind(&circle.id)
    .fetch_optional(&mut *tx)
    .await?;
    let (target, invited) = found.ok_or_else(|| ApiError::bad(NO_PENDING))?;
    let accept = action(body.get("action")).ok_or_else(|| ApiError::bad(BAD_ACTION))?;
    if accept && invited {
        return Err(ApiError::bad(NOT_THEIRS));
    }
    if accept && matches!(Pair::of(&links::of_pair(&mut tx, &circle.id, &target).await?), Pair::Member(_)) {
        return Err(ApiError::bad(USER_ALREADY_MEMBER));
    }
    links::answer(&mut tx, &link_id, accept).await?;
    let kind = if accept { Kind::LcJoinApproved } else { Kind::LcJoinRejected };
    let mut out = Outbox::new(&st.core);
    let d = Dispatch::new(kind, Audience::User(&target), json!({"lc_name": circle.title}))
        .about(&circle.id)
        .occurrence(&link_id)
        .by(me);
    out.dispatch(&mut tx, &d).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message(if accept { ACCEPTED } else { REJECTED }))
}
