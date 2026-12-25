//! `GET dashboard/events/my-invites/` (`MyEventInvitesAPI`,
//! `manage_views.py`): the pending collaborator invites the caller answers
//! for ([`Answerer`]), newest first, as `MyEventInviteSerializer` shows
//! them: the collaborator plus the event's id, title, start and cover.
//!
//! Invites of cancelled or deleted events are left out, and the list stops
//! at [`LIMIT`] (W4-EVT-12). Admins see what the rule gives them.

use axum::extract::State;
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult, Message};
use platform::sql::fetch_in;
use platform::time::drf_datetime;
use serde_json::Value;

use super::collab::responders::{Answerer, EVENT_CAMPUS, Entity};
use crate::EventsState;
use crate::connections::{self, COLLAB_COLUMNS, COLLAB_IN, CollabRow};

/// The most invites listed.
pub const LIMIT: usize = 500;

/// The most rows read before the campus IG rows of other campuses drop out.
const SCAN: usize = 4 * LIMIT;

/// A pending invite with its event.
#[derive(Debug, Clone, sqlx::FromRow)]
struct Row {
    #[sqlx(flatten)]
    invite: CollabRow,
    event_id: String,
    event_title: String,
    event_start: NaiveDateTime,
    event_cover: Option<String>,
    event_campus: Option<String>,
}

/// `GET my-invites/`.
pub async fn my_invites(State(st): State<EventsState>, user: AuthUser) -> ApiResult<Response> {
    let core = &st.core;
    let roles = core.permissions.roles(user.id()).await?;
    let mut conn = core.pool.acquire().await?;
    let me = Answerer::of(&mut conn, user.id(), &roles).await?;
    let sql = format!(
        "SELECT {COLLAB_COLUMNS}, e.id AS event_id, e.title AS event_title, e.start_datetime AS event_start,
                e.cover_image AS event_cover, {EVENT_CAMPUS} AS event_campus
         FROM events_connection ec JOIN events e ON e.id = ec.event_id
         WHERE ec.invite_status = 'pending' AND ec.entity_type IN {COLLAB_IN}
           AND e.deleted_at IS NULL AND e.status <> 'cancelled' AND ec.entity_id IN ({{ids}})
         ORDER BY ec.created_at DESC, ec.id DESC LIMIT {SCAN}"
    );
    let rows: Vec<Row> = fetch_in(&mut *conn, &sql, &[], &me.entity_ids()).await?;
    drop(conn);
    let rows: Vec<Row> = rows
        .into_iter()
        .filter(|r| {
            let kind = r.invite.entity_type.as_deref().unwrap_or_default();
            Entity::of(kind, &r.invite.entity_id, r.event_campus.as_deref()).is_some_and(|e| me.answers(e))
        })
        .take(LIMIT)
        .collect();
    let collabs: Vec<CollabRow> = rows.iter().map(|r| r.invite.clone()).collect();
    let shown = connections::show_all(core, &collabs).await?;
    let invites: Vec<Value> = shown
        .into_iter()
        .zip(&rows)
        .map(|(mut v, r)| {
            v["event_id"] = Value::String(r.event_id.clone());
            v["event_title"] = Value::String(r.event_title.clone());
            v["event_start_datetime"] = Value::String(drf_datetime(r.event_start));
            v["event_cover_image"] = core.media.stored_url(r.event_cover.as_deref()).map_or(Value::Null, Value::String);
            v
        })
        .collect();
    Ok(envelope::ok_with(&Message::general("Pending invites retrieved."), &invites))
}
