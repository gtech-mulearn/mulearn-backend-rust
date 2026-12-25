//! Invitations a lead sends: `POST invite/{circle_id}/` (`CircleInviteAPI`,
//! views:1500-1575; `CircleInviteSerializer`, ser:761-776), `POST
//! members/add/{circle_id}/` (`CircleMemberAddAPI`, views:1442-1497) and
//! `GET invite/sent/{circle_id}/` (`CircleSentInvitesAPI`, views:1642-1680).
//!
//! What changed (W4-LC-19, owner decision A-Q4; W4-LC-5):
//! - `members/add/` sends an invitation the user must accept, never a
//!   membership; it answers "Invitation sent successfully";
//! - `lead` on an invitation is read but ignored: the lead changes only
//!   through `transfer-lead/`;
//! - each lead may send [`RATE`] invitations a day;
//! - a user who has asked to join is not invited too (their request waits
//!   for an answer), and the pair keeps one live link.

use std::time::Duration;

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors, boolean_field};
use platform::pagination::query_last;
use platform::throttle::Rate;
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::json;
use sqlx::MySqlPool;

use super::links::{self, Pair};
use crate::CirclesState;
use crate::access::{self, Circle, failed, standing};
use crate::people::{self, by_muid};

/// Invitations one lead may send a day.
pub const RATE: Rate = Rate { limit: 50, period: Duration::from_hours(24) };
/// An invitation by someone who is not a lead.
pub const NOT_LEAD_INVITE: &str = "Only the circle lead or creator can send invitations";
/// `members/add/` by someone who is not a lead.
pub const NOT_LEAD_ADD: &str = "Only the circle lead or creator can add members";
/// The invitation body failed, the field errors in `response`.
pub const INVALID: &str = "Invalid data";
/// The serializer's unknown μID.
pub const NO_SUCH_MUID: &str = "No user found with this muid.";
/// The user is a member already.
pub const ALREADY_MEMBER: &str = "User is already a member of this circle";
/// An invitation is waiting already.
pub const INVITE_PENDING: &str = "An invitation is already pending for this user";
/// The user has asked to join (W4-LC-5).
pub const HAS_REQUEST: &str = "This user has already asked to join. Answer their join request instead.";
/// An invitation sent.
pub const SENT: &str = "Invitation sent successfully";
/// The sent list, read by someone who is not a lead.
pub const NOT_LEAD_SENT: &str = "Only the circle lead or creator can view sent invitations";
/// The sent list read.
pub const SENT_FETCHED: &str = "Sent invitations fetched successfully";

/// `muid`: a required text with no length limit.
const MUID: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// The user the invitation body names, or its field errors.
async fn invitee(pool: &MySqlPool, body: &Body) -> sqlx::Result<Result<String, Errors>> {
    if let Some(e) = body.shape_errors() {
        return Ok(Err(e));
    }
    let mut errors = Errors::default();
    let mut found = None;
    match body.char("muid", &MUID, true) {
        Err(e) => errors.add("muid", e),
        Ok(muid) => match by_muid(pool, muid.as_deref().unwrap_or_default()).await? {
            Some(id) => found = Some(id),
            None => errors.add("muid", NO_SUCH_MUID),
        },
    }
    if let Some(Err(e)) = body.get("lead").map(|v| boolean_field(v, false)) {
        errors.add("lead", e);
    }
    Ok(match found {
        Some(id) if errors.is_empty() => Ok(id),
        _ => Err(errors),
    })
}

/// `POST invite/{circle_id}/` with `muid` (and `lead`, ignored).
pub async fn invite(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let circle = access::circle(&st.core.pool, &circle_id).await?;
    if !standing(&st.core.pool, &circle, user.id()).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_INVITE));
    }
    let target = invitee(&st.core.pool, &body).await?.map_err(|e| failed(INVALID, e))?;
    send(&st, &circle, user.id(), &target, NOT_LEAD_INVITE).await
}

/// `POST members/add/{circle_id}/` with `muid`: an invitation.
pub async fn add(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let circle = access::circle(&st.core.pool, &circle_id).await?;
    if !standing(&st.core.pool, &circle, user.id()).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_ADD));
    }
    let target = people::target(&st.core.pool, &body).await?;
    send(&st, &circle, user.id(), &target, NOT_LEAD_ADD).await
}

/// Invites `target` to `circle` from `me`, with the checks again under the
/// circle's lock; `not_lead` refuses a caller who lost the lead meanwhile.
async fn send(st: &CirclesState, circle: &Circle, me: &str, target: &str, not_lead: &str) -> ApiResult<Response> {
    let mut tx = access::begin(&st.core.pool, me).await?;
    let circle = access::locked_circle(&mut tx, &circle.id).await?;
    if !standing(&mut *tx, &circle, me).await?.leads() {
        return Err(ApiError::bad(not_lead));
    }
    match Pair::of(&links::of_pair(&mut tx, &circle.id, target).await?) {
        Pair::Member(_) => return Err(ApiError::bad(ALREADY_MEMBER)),
        Pair::Invited(_) => return Err(ApiError::bad(INVITE_PENDING)),
        Pair::Requested(_) => return Err(ApiError::bad(HAS_REQUEST)),
        Pair::Outside => {}
    }
    st.invites.check(me)?;
    let link = links::add_pending(&mut tx, &circle.id, target, Some(me)).await?;
    let mut out = Outbox::new(&st.core);
    let d = Dispatch::new(Kind::LcInvite, Audience::User(target), json!({"lc_name": circle.title}))
        .about(&circle.id)
        .occurrence(&link)
        .by(me);
    out.dispatch(&mut tx, &d).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message(SENT))
}

#[derive(sqlx::FromRow)]
struct Row {
    link_id: String,
    user_id: String,
    full_name: String,
    muid: String,
    is_lead_invite: Option<bool>,
    accepted: Option<bool>,
    invited_at: NaiveDateTime,
}

#[derive(Serialize)]
struct Sent {
    link_id: String,
    user_id: String,
    full_name: String,
    profile_pic: Option<String>,
    muid: String,
    is_lead_invite: Option<bool>,
    status: &'static str,
    invited_at: String,
}

/// An invitation's state as the sent list names it.
///
/// ```
/// use circles::membership::invite::status_of;
/// assert_eq!(status_of(None), "pending");
/// assert_eq!(status_of(Some(true)), "accepted");
/// assert_eq!(status_of(Some(false)), "rejected");
/// ```
pub fn status_of(accepted: Option<bool>) -> &'static str {
    match accepted {
        None => "pending",
        Some(true) => "accepted",
        Some(false) => "rejected",
    }
}

/// `GET invite/sent/{circle_id}/`, `status` pending, accepted or rejected.
pub async fn sent(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let circle = access::circle(pool, &circle_id).await?;
    if !standing(pool, &circle, user.id()).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_SENT));
    }
    let status = match query_last(raw.as_deref(), "status").as_deref() {
        Some("pending") => " AND l.accepted IS NULL",
        Some("accepted") => " AND l.accepted = 1",
        Some("rejected") => " AND l.accepted = 0",
        _ => "",
    };
    let sql = format!(
        "SELECT l.id AS link_id, u.id AS user_id, u.full_name, u.muid, l.lead AS is_lead_invite, l.accepted, \
         l.created_at AS invited_at FROM user_circle_link l JOIN `user` u ON u.id = l.user_id \
         WHERE l.circle_id = ? AND l.is_invited = 1{status} AND {} ORDER BY l.created_at, l.id",
        platform::db::ACTIVE
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&circle.id).fetch_all(pool).await?;
    let ids: Vec<String> = rows.iter().map(|r| r.user_id.clone()).collect();
    let pictures = people::pictures(&st.core, &ids).await;
    let shown: Vec<Sent> = rows
        .into_iter()
        .map(|r| Sent {
            profile_pic: pictures.get(&r.user_id).cloned().flatten(),
            status: status_of(r.accepted),
            invited_at: drf_datetime(r.invited_at),
            link_id: r.link_id,
            user_id: r.user_id,
            full_name: r.full_name,
            muid: r.muid,
            is_lead_invite: r.is_lead_invite,
        })
        .collect();
    Ok(envelope::ok_with(&Message::general(SENT_FETCHED), &shown))
}
