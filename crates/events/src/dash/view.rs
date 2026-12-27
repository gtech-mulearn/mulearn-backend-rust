//! `GET dashboard/events/{id}/` and `POST`/`DELETE {id}/interest/`
//! (`EventDetailAPI`, `EventInterestAPI`, `public_views.py`).
//!
//! **The detail** shows a live event to its managers and `event.view_any`, and to
//! anyone else only under the visibility rule. A draft, pending or rejected event is
//! shown to its managers and `event.view_any`, and a pending one also to whoever
//! decides its current review stage (W4-EVT-6). Anyone else is told "Event
//! not found.". The registration URL and the online link are shown to
//! managers, `event.view_any`, and a viewer who can register: a published or
//! ongoing event whose karma gate they meet.
//!
//! **Interest** may be marked on a published or ongoing event that has not
//! ended (W4-EVT-9) and that the caller may see; the count goes up once.
//! Removing it lowers the count only when a mark was removed, never below
//! zero (W4-EVT-9: Django's unguarded decrement drifted and failed at 0).

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::Utc;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::permission::Permission;
use serde_json::json;

use super::review::approves;
use super::status::is_pending;
use super::{access, load, load_detail, not_found, people, visible};
use crate::EventsState;
use crate::detail::{self, Seen, Shape};
use crate::visibility::Viewer;

/// `GET {id}/`.
pub async fn detail(State(st): State<EventsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let row = load_detail(&mut conn, &id, true).await?.ok_or_else(not_found)?;
    let e = &row.event;
    let roles = st.core.permissions.roles(user.id()).await?;
    let manager = st.core.permissions.everywhere(&user, Permission::EventViewAny).await?
        || access::manages(&mut conn, user.id(), &e.id).await?;
    let seen_by_rule = if manager {
        false
    } else if matches!(e.status.as_str(), "draft" | "rejected") || is_pending(&e.status) {
        let reviewer = st.core.permissions.everywhere(&user, Permission::EventReview).await?;
        if !(is_pending(&e.status) && approves(&mut conn, user.id(), (&roles, reviewer), e).await?) {
            return Err(not_found());
        }
        false
    } else {
        let viewer = Viewer::user(&mut *conn, user.id()).await?;
        if !visible(&mut conn, &viewer, &e.id).await? {
            return Err(not_found());
        }
        true
    };
    let karma = people::karma(&mut conn, user.id()).await?;
    let interested: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM events_interest WHERE event_id = ? AND user_id = ?)")
            .bind(&e.id)
            .bind(user.id())
            .fetch_one(&mut *conn)
            .await?;
    drop(conn);
    let gate = i64::try_from(e.min_karma.unwrap_or(0)).unwrap_or(i64::MAX);
    let registers = seen_by_rule && matches!(e.status.as_str(), "published" | "ongoing") && karma >= gate;
    let shape = Shape {
        viewer: Some(Seen { karma, interested }),
        people: true,
        all_collaborators: false,
        links: manager || registers,
    };
    let body = detail::build(&st.core, &row, shape).await?;
    Ok(envelope::ok_with(&Message::general("Event detail retrieved."), &body))
}

/// `POST {id}/interest/`.
pub async fn interest(State(st): State<EventsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let ev = load(&mut tx, &id, true, true).await?.ok_or_else(not_found)?;
    if !st.core.permissions.everywhere(&user, Permission::EventViewAny).await?
        && !access::manages(&mut tx, user.id(), &ev.id).await?
    {
        let viewer = Viewer::user(&mut *tx, user.id()).await?;
        if !visible(&mut tx, &viewer, &ev.id).await? {
            return Err(not_found());
        }
    }
    let ended = ev.end_datetime < Utc::now().naive_utc();
    if !matches!(ev.status.as_str(), "published" | "ongoing") || ended {
        return Err(ApiError::bad("Cannot express interest in an unpublished event."));
    }
    let gate = i64::try_from(ev.min_karma.unwrap_or(0)).unwrap_or(i64::MAX);
    if gate > 0 && people::karma(&mut tx, user.id()).await? < gate {
        let need = notify::team::audit::thousands(gate);
        return Err(ApiError::bad(format!("You need {need} karma to access this event.")));
    }
    let added = sqlx::query(
        "INSERT IGNORE INTO events_interest (id, event_id, user_id, expressed_at) VALUES (?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&ev.id)
    .bind(user.id())
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if added {
        sqlx::query("UPDATE events SET interest_count = interest_count + 1 WHERE id = ?")
            .bind(&ev.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let text = if added {
        "You're now marked as interested in this event."
    } else {
        "You have already expressed interest in this event."
    };
    let body = json!({ "event_id": id, "user_id": user.id(), "status": "interested" });
    Ok(envelope::ok_with(&Message::general(text), &body))
}

/// `DELETE {id}/interest/`.
pub async fn uninterest(State(st): State<EventsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let removed = sqlx::query("DELETE FROM events_interest WHERE event_id = ? AND user_id = ?")
        .bind(&id)
        .bind(user.id())
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if removed == 0 {
        return Err(ApiError::bad("You have not expressed interest in this event."));
    }
    sqlx::query("UPDATE events SET interest_count = GREATEST(interest_count, 1) - 1 WHERE id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Your interest has been removed."))
}
