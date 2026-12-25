//! `POST meeting/create/{circle_id}/`, `PUT` and `DELETE` on
//! `meeting/edit/{meet_id}/` and `meeting/delete/{meet_id}/`
//! (`LearningCircleMeetingView`, views:319-411), for the circle's lead or
//! creator.
//!
//! A create writes the meeting, its creator's attendee row (joined) and the
//! members' `LC_MEETING_SCHEDULED` notifications in one transaction, after
//! the caller's and the circle's locks. An edit checks the stored meeting
//! with the sent fields over it ([`super::plan`], W4-LC-4). A delete takes
//! the attendee rows with it (their foreign key); karma already given
//! stays, as in Django.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors};
use serde_json::json;

use super::plan::{Plan, plan};
use super::{fields, time};
use crate::CirclesState;
use crate::access::{self, failed, now, standing};

/// A create by someone who is not a lead.
pub const NOT_LEAD_CREATE: &str = "Only the circle lead or creator can create meetings";
/// A create refused, the errors in `response`.
pub const CREATE_FAILED: &str = "Circle Meeting creation failed";
/// A create done.
pub const CREATED: &str = "Circle Meeting created successfully";
/// An edit by someone who is not a lead.
pub const NOT_EDITOR: &str = "You do not have permission to edit this Circle Meeting";
/// An edit refused, the errors in `response`.
pub const UPDATE_FAILED: &str = "Circle Meeting update failed";
/// An edit done.
pub const UPDATED: &str = "Circle Meeting updated successfully";
/// A delete by someone who is not a lead.
pub const NOT_DELETER: &str = "You do not have permission to delete this Circle Meeting";
/// A delete done.
pub const DELETED: &str = "Circle Meeting deleted successfully";

/// `serializer.errors` of a `validate()` failure.
fn non_field(text: &str) -> Errors {
    let mut e = Errors::default();
    e.add("non_field_errors", text);
    e
}

/// `POST meeting/create/{circle_id}/`.
pub async fn create(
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
        return Err(ApiError::bad(NOT_LEAD_CREATE));
    }
    let at = now();
    let sent = fields::read(&body, true, at).map_err(|e| failed(CREATE_FAILED, e))?;
    let p = plan(sent, None).map_err(|m| failed(CREATE_FAILED, non_field(m)))?;
    let mut tx = access::begin(pool, me).await?;
    let circle = access::locked_circle(&mut tx, &circle.id).await?;
    if !standing(&mut *tx, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_LEAD_CREATE));
    }
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO circle_meeting_log (id, circle_id, meet_code, title, description, mode, is_report_needed, \
         report_description, coord_x, coord_y, meet_place, meet_link, meet_time, duration, is_report_submitted, \
         is_approved, report_text, created_by, created_at, updated_at, is_recurring, recurrence_type, recurrence) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 0, NULL, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&circle.id)
    .bind(time::code())
    .bind(&p.title)
    .bind(&p.description)
    .bind(&p.mode)
    .bind(p.is_report_needed)
    .bind(&p.report_description)
    .bind(p.coord_x)
    .bind(p.coord_y)
    .bind(&p.meet_place)
    .bind(&p.meet_link)
    .bind(p.meet_time)
    .bind(p.duration)
    .bind(me)
    .bind(at)
    .bind(at)
    .bind(p.is_recurring)
    .bind(&p.recurrence_type)
    .bind(p.recurrence)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO circle_meet_attendees (id, user_id, meet_id, is_joined, joined_at, is_report_submitted, \
         is_lc_approved, created_at, updated_at) VALUES (?, ?, ?, 1, ?, 0, 0, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(me)
    .bind(&id)
    .bind(at)
    .bind(at)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    let mut out = Outbox::new(&st.core);
    let context = json!({"lc_name": circle.title, "meet_time": time::notice_time(p.meet_time)});
    let d = Dispatch::new(Kind::LcMeetingScheduled, Audience::CircleMembers(&circle.id), context)
        .about(&circle.id)
        .occurrence(&id)
        .by(me);
    out.dispatch(&mut tx, &d).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message(CREATED))
}

/// `PUT meeting/edit/{meet_id}/` and `PUT meeting/delete/{meet_id}/`.
pub async fn edit(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(meet_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let (pool, me) = (&st.core.pool, user.id());
    let stored = access::meeting(pool, &meet_id).await?;
    let circle = access::circle(pool, &stored.circle_id).await?;
    if !standing(pool, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_EDITOR));
    }
    let sent = fields::read(&body, false, now()).map_err(|e| failed(UPDATE_FAILED, e))?;
    let mut tx = access::begin(pool, me).await?;
    let circle = access::locked_circle(&mut tx, &circle.id).await?;
    let stored = access::locked_meeting(&mut tx, &meet_id).await?;
    if !standing(&mut *tx, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_EDITOR));
    }
    let p = plan(sent, Some(&stored)).map_err(|m| failed(UPDATE_FAILED, non_field(m)))?;
    update(&mut tx, &meet_id, &p).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(UPDATED))
}

/// Writes every column of `p` to the meeting `id`.
async fn update(tx: &mut sqlx::Transaction<'_, sqlx::MySql>, id: &str, p: &Plan) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE circle_meeting_log SET title = ?, description = ?, mode = ?, is_report_needed = ?, \
         report_description = ?, coord_x = ?, coord_y = ?, meet_place = ?, meet_link = ?, meet_time = ?, duration = ?, \
         is_recurring = ?, recurrence_type = ?, recurrence = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&p.title)
    .bind(&p.description)
    .bind(&p.mode)
    .bind(p.is_report_needed)
    .bind(&p.report_description)
    .bind(p.coord_x)
    .bind(p.coord_y)
    .bind(&p.meet_place)
    .bind(&p.meet_link)
    .bind(p.meet_time)
    .bind(p.duration)
    .bind(p.is_recurring)
    .bind(&p.recurrence_type)
    .bind(p.recurrence)
    .bind(now())
    .bind(id)
    .execute(&mut **tx)
    .await
    .map(drop)
}

/// `DELETE meeting/delete/{meet_id}/` and `DELETE meeting/edit/{meet_id}/`.
pub async fn delete(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(meet_id): Path<String>,
) -> ApiResult<Response> {
    let (pool, me) = (&st.core.pool, user.id());
    let stored = access::meeting(pool, &meet_id).await?;
    let mut tx = access::begin(pool, me).await?;
    let circle = access::locked_circle(&mut tx, &stored.circle_id).await?;
    access::locked_meeting(&mut tx, &meet_id).await?;
    if !standing(&mut *tx, &circle, me).await?.leads() {
        return Err(ApiError::bad(NOT_DELETER));
    }
    sqlx::query("DELETE FROM circle_meeting_log WHERE id = ?").bind(&meet_id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(DELETED))
}
