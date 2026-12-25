//! `GET meeting/info/{meet_id}/` (`LearningCircleMeetingInfoAPI`,
//! views:253-274; `CircleMeetupInfoSerializer`, ser:483-597): one meeting
//! and its attendees, for a login.
//!
//! Three queries and one batch of pictures: the meeting, its circle and
//! the caller's membership, then the attendees with `is_same_org` worked
//! out in SQL (W4-LC-14). The attendees are active accounts, in the order
//! they signed up. `meet_link` follows the lists' rule (W4-LC-18), and
//! `meet_code` is the meeting creator's alone, as in Django.

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::time::drf_datetime;
use serde::Serialize;

use super::rows::coord;
use super::time;
use crate::CirclesState;
use crate::access::{self, NO_MEETING, now};
use crate::people;

/// The meeting fetched.
pub const FETCHED: &str = "Meeting fetched successfully";

#[derive(sqlx::FromRow)]
struct Place {
    ig: String,
    creator: String,
    member: bool,
}

#[derive(sqlx::FromRow)]
struct Row {
    user_id: String,
    full_name: String,
    is_joined: bool,
    is_report_submitted: bool,
    is_same_org: bool,
}

#[derive(Serialize)]
#[expect(clippy::struct_excessive_bools, reason = "the wire keys")]
struct Attendee {
    user_id: String,
    full_name: String,
    is_joined: bool,
    is_creator: bool,
    is_report_submitted: bool,
    profile_pic: Option<String>,
    is_same_org: bool,
}

#[derive(Serialize)]
#[expect(clippy::struct_excessive_bools, reason = "the wire keys")]
struct Info {
    id: String,
    title: String,
    description: String,
    mode: String,
    meet_place: String,
    meet_link: Option<String>,
    meet_time: String,
    ig: String,
    is_report_needed: bool,
    report_description: Option<String>,
    coord_x: f64,
    coord_y: f64,
    duration: i32,
    is_started: bool,
    is_ended: bool,
    attendees: Vec<Attendee>,
    is_member: bool,
    meet_code: Option<String>,
    created_by_id: String,
}

const ATTENDEES: &str = concat!(
    "SELECT a.user_id, u.full_name, a.is_joined, a.is_report_submitted, EXISTS (SELECT 1 FROM ",
    "user_organization_link mine JOIN user_organization_link theirs ON theirs.org_id = mine.org_id ",
    "WHERE mine.user_id = ? AND theirs.user_id = a.user_id) AS is_same_org FROM circle_meet_attendees a ",
    "JOIN `user` u ON u.id = a.user_id WHERE a.meet_id = ? AND ",
    platform::active_user!(),
    " ORDER BY a.created_at, a.id"
);

/// `GET meeting/info/{meet_id}/`.
pub async fn info(State(st): State<CirclesState>, user: AuthUser, Path(meet_id): Path<String>) -> ApiResult<Response> {
    let (pool, me) = (&st.core.pool, user.id());
    let m = access::meeting(pool, &meet_id).await?;
    let circle: Option<Place> = sqlx::query_as(
        "SELECT ig.name AS ig, lc.created_by AS creator, EXISTS (SELECT 1 FROM user_circle_link l \
         WHERE l.circle_id = lc.id AND l.user_id = ? AND l.accepted = 1) AS member FROM learning_circle lc \
         JOIN interest_group ig ON ig.id = lc.ig_id WHERE lc.id = ?",
    )
    .bind(me)
    .bind(&m.circle_id)
    .fetch_optional(pool)
    .await?;
    let circle = circle.ok_or_else(|| ApiError::bad(NO_MEETING))?;
    let rows: Vec<Row> = sqlx::query_as(ATTENDEES).bind(me).bind(&m.id).fetch_all(pool).await?;
    let ids: Vec<String> = rows.iter().map(|r| r.user_id.clone()).collect();
    let mut pics = people::pictures(&st.core, &ids).await;
    let attendees = rows
        .into_iter()
        .map(|r| Attendee {
            is_creator: r.user_id == m.created_by,
            profile_pic: pics.remove(&r.user_id).flatten(),
            user_id: r.user_id,
            full_name: r.full_name,
            is_joined: r.is_joined,
            is_report_submitted: r.is_report_submitted,
            is_same_org: r.is_same_org,
        })
        .collect();
    let is_member = m.created_by == me || circle.member;
    let sees_link = is_member || circle.creator == me;
    let at = now();
    let body = Info {
        is_started: time::started(m.meet_time, at),
        is_ended: time::ended(m.meet_time, m.duration, at),
        meet_time: drf_datetime(m.meet_time),
        meet_link: m.meet_link.filter(|_| sees_link),
        meet_code: (m.created_by == me).then_some(m.meet_code),
        coord_x: coord(m.coord_x),
        coord_y: coord(m.coord_y),
        id: m.id,
        title: m.title,
        description: m.description,
        mode: m.mode,
        meet_place: m.meet_place,
        ig: circle.ig,
        is_report_needed: m.is_report_needed,
        report_description: m.report_description,
        duration: m.duration,
        attendees,
        is_member,
        created_by_id: m.created_by,
    };
    Ok(envelope::ok_with(&Message::general(FETCHED), &body))
}
