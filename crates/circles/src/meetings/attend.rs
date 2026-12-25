//! Attendance: `POST` and `DELETE meeting/rsvp/{meet_id}/`
//! (`LearningCircleRSVPAPI`, views:414-490) and joining (`POST`) or
//! leaving (`DELETE`) on `meeting/join/{meet_id}/` and
//! `meeting/leave/{meet_id}/` (`LearningCircleJoinAPI`, views:493-577).
//!
//! Each runs under the caller's and the meeting's locks (W4-LC-5) and
//! reads all of the caller's attendee rows of the meeting, so a duplicate
//! row cannot hide a join. Joining gives `#lc-meet-join` once per meeting
//! (W4-LC-16); a joined attendee cannot leave (W4-LC-16), and an RSVP is
//! withdrawn under the RSVP rule on either route (W4-LC-12). The join code
//! is compared case aside (W4-LC-13).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::Outbox;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use serde_json::Value;
use sqlx::{MySql, Transaction};

use super::time;
use crate::CirclesState;
use crate::access::{self, Meeting, now, standing};
use crate::karma::JOIN;

/// RSVP by a non-member.
pub const NOT_MEMBER_RSVP: &str = "Only circle members can RSVP to this meeting";
/// RSVP after the start.
pub const STARTED: &str = "Meeting has already started";
/// RSVP after the end.
pub const OVER: &str = "Meeting has already ended";
/// A second RSVP.
pub const ALREADY_RSVP: &str = "You have already RSVP'd for the Circle Meeting";
/// RSVP done.
pub const RSVPED: &str = "You have successfully RSVP'd for the Circle Meeting";
/// RSVP withdrawal by a non-member.
pub const NOT_MEMBER_UNRSVP: &str = "Only circle members can modify RSVP for this meeting";
/// No RSVP to withdraw.
pub const NO_RSVP: &str = "You have not RSVP'd for this meeting";
/// The RSVP became a join.
pub const JOINED_RSVP: &str = "Cannot remove RSVP after joining the meeting";
/// Too close to the start.
pub const RSVP_CLOSED: &str = "Cannot remove RSVP within 30 minutes of the meeting start time";
/// RSVP withdrawn.
pub const UNRSVPED: &str = "Your RSVP has been successfully removed";
/// A join by a non-member.
pub const NOT_MEMBER_JOIN: &str = "Only circle members can join this meeting";
/// A join before the start.
pub const NOT_STARTED: &str = "You can only join the Circle Meeting after it has started";
/// A join after the end.
pub const ENDED: &str = "The Circle Meeting has already ended";
/// A wrong or missing code.
pub const BAD_CODE: &str = "Invalid Circle Meeting code";
/// A second join.
pub const ALREADY_JOINED: &str = "You have already joined the Circle Meeting";
/// Joined.
pub const JOINED: &str = "You have successfully joined the Circle Meeting";
/// Nothing to leave.
pub const NOT_JOINED: &str = "You have not joined the Circle Meeting";
/// The attendee report is in.
pub const REPORTED: &str = "You have already submitted the report";
/// A joined attendee tried to leave (W4-LC-16).
pub const NO_LEAVING: &str = "You cannot leave the Circle Meeting after joining it";
/// Left.
pub const LEFT: &str = "Removed for meetup attendee list.";

/// The caller's attendee rows of one meeting, oldest first: `(id, joined, reported)`.
#[derive(Debug, Default)]
struct Rows(Vec<(String, bool, bool)>);

impl Rows {
    /// The caller's rows of `meet`, locked.
    async fn of(tx: &mut Transaction<'_, MySql>, meet: &str, user: &str) -> sqlx::Result<Self> {
        let rows = sqlx::query_as(
            "SELECT id, is_joined, is_report_submitted FROM circle_meet_attendees WHERE meet_id = ? AND user_id = ? \
             ORDER BY created_at, id FOR UPDATE",
        )
        .bind(meet)
        .bind(user)
        .fetch_all(&mut **tx)
        .await?;
        Ok(Self(rows))
    }

    /// No row at all.
    fn none(&self) -> bool {
        self.0.is_empty()
    }

    /// Some row is a join.
    fn joined(&self) -> bool {
        self.0.iter().any(|r| r.1)
    }

    /// Some row has its report in.
    fn reported(&self) -> bool {
        self.0.iter().any(|r| r.2)
    }
}

/// The meeting, locked after the caller, and whether the caller belongs to
/// its circle.
async fn open(st: &CirclesState, me: &str, meet_id: &str) -> ApiResult<(Transaction<'static, MySql>, Meeting, bool)> {
    let mut tx = access::begin(&st.core.pool, me).await?;
    let m = access::locked_meeting(&mut tx, meet_id).await?;
    let circle = access::circle(&mut *tx, &m.circle_id).await?;
    let belongs = standing(&mut *tx, &circle, me).await?.belongs();
    Ok((tx, m, belongs))
}

/// Deletes the caller's rows of `meet`.
async fn drop_rows(tx: &mut Transaction<'_, MySql>, meet: &str, user: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM circle_meet_attendees WHERE meet_id = ? AND user_id = ?")
        .bind(meet)
        .bind(user)
        .execute(&mut **tx)
        .await
        .map(drop)
}

/// Writes an attendee row of `meet` for `user`, joined or not.
async fn insert(tx: &mut Transaction<'_, MySql>, meet: &str, user: &str, joined: bool) -> sqlx::Result<()> {
    let at = now();
    sqlx::query(
        "INSERT INTO circle_meet_attendees (id, user_id, meet_id, is_joined, joined_at, is_report_submitted, \
         is_lc_approved, created_at, updated_at) VALUES (?, ?, ?, ?, ?, 0, 0, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user)
    .bind(meet)
    .bind(joined)
    .bind(joined.then_some(at))
    .bind(at)
    .bind(at)
    .execute(&mut **tx)
    .await
    .map(drop)
}

/// `POST meeting/rsvp/{meet_id}/`.
pub async fn rsvp(State(st): State<CirclesState>, user: AuthUser, Path(meet_id): Path<String>) -> ApiResult<Response> {
    let me = user.id();
    let (mut tx, m, belongs) = open(&st, me, &meet_id).await?;
    let at = now();
    let refusal = if !belongs {
        Some(NOT_MEMBER_RSVP)
    } else if time::started(m.meet_time, at) {
        Some(STARTED)
    } else if time::ended(m.meet_time, m.duration, at) {
        Some(OVER)
    } else if !Rows::of(&mut tx, &m.id, me).await?.none() {
        Some(ALREADY_RSVP)
    } else {
        None
    };
    if let Some(text) = refusal {
        return Err(ApiError::bad(text));
    }
    insert(&mut tx, &m.id, me, false).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(RSVPED))
}

/// `DELETE meeting/rsvp/{meet_id}/`.
pub async fn unrsvp(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(meet_id): Path<String>,
) -> ApiResult<Response> {
    let me = user.id();
    let (mut tx, m, belongs) = open(&st, me, &meet_id).await?;
    if !belongs {
        return Err(ApiError::bad(NOT_MEMBER_UNRSVP));
    }
    let rows = Rows::of(&mut tx, &m.id, me).await?;
    let refusal = if rows.none() {
        Some(NO_RSVP)
    } else if rows.joined() {
        Some(JOINED_RSVP)
    } else if !time::rsvp_open(m.meet_time, now()) {
        Some(RSVP_CLOSED)
    } else {
        None
    };
    if let Some(text) = refusal {
        return Err(ApiError::bad(text));
    }
    drop_rows(&mut tx, &m.id, me).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(UNRSVPED))
}

/// The code sent, when it is a text.
fn sent_code(body: &Body) -> Option<&str> {
    match body.get("meet_code") {
        Some(Value::String(code)) if !code.is_empty() => Some(code),
        _ => None,
    }
}

/// `POST meeting/join/{meet_id}/` and `POST meeting/leave/{meet_id}/`.
pub async fn join(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(meet_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let me = user.id();
    let (mut tx, m, belongs) = open(&st, me, &meet_id).await?;
    let at = now();
    let refusal = if !belongs {
        Some(NOT_MEMBER_JOIN)
    } else if !time::started(m.meet_time, at) {
        Some(NOT_STARTED)
    } else if time::ended(m.meet_time, m.duration, at) {
        Some(ENDED)
    } else if !sent_code(&body).is_some_and(|c| time::same_code(c, &m.meet_code)) {
        Some(BAD_CODE)
    } else {
        None
    };
    if let Some(text) = refusal {
        return Err(ApiError::bad(text));
    }
    let rows = Rows::of(&mut tx, &m.id, me).await?;
    if rows.joined() {
        return Err(ApiError::bad(ALREADY_JOINED));
    }
    match rows.0.first() {
        Some((id, ..)) => {
            sqlx::query("UPDATE circle_meet_attendees SET is_joined = 1, joined_at = ?, updated_at = ? WHERE id = ?")
                .bind(at)
                .bind(at)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        None => insert(&mut tx, &m.id, me, true).await?,
    }
    let mut out = Outbox::new(&st.core);
    tasks::karma::award(&mut tx, Some(&mut out), &JOIN.grant(me, &m.id), &[me]).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message(JOINED))
}

/// `DELETE meeting/leave/{meet_id}/` and `DELETE meeting/join/{meet_id}/`:
/// no membership check, as in Django.
pub async fn leave(State(st): State<CirclesState>, user: AuthUser, Path(meet_id): Path<String>) -> ApiResult<Response> {
    let me = user.id();
    let mut tx = access::begin(&st.core.pool, me).await?;
    let m = access::locked_meeting(&mut tx, &meet_id).await?;
    let rows = Rows::of(&mut tx, &m.id, me).await?;
    let refusal = if rows.none() {
        Some(NOT_JOINED)
    } else if rows.reported() {
        Some(REPORTED)
    } else if rows.joined() {
        Some(NO_LEAVING)
    } else if !time::rsvp_open(m.meet_time, now()) {
        Some(RSVP_CLOSED)
    } else {
        None
    };
    if let Some(text) = refusal {
        return Err(ApiError::bad(text));
    }
    drop_rows(&mut tx, &m.id, me).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(LEFT))
}
