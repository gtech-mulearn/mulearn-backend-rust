//! `GET dashboard/events/admin/`, `POST admin/{id}/approve/`,
//! `admin/{id}/reject/` and `PATCH admin/{id}/feature/`
//! (`AdminEvent{List,Approve,Reject,Feature}API`, `admin_views.py`): the
//! Admins' tier (`event.review`).
//!
//! - The list holds every event, cancelled ones too, filtered by `status`,
//!   `organiser_type`, `created_by`, `scope` and `is_featured`, searched by
//!   title, description, city and organiser name.
//! - An approval moves `pending_campus_approval` to `pending_approval` (a
//!   campus organiser: published) and the other review states to published,
//!   settled against the clock.
//! - Featuring takes a boolean `is_featured` (DRF's spellings), or toggles
//!   without one. Anything else is a 400, and setting the value an event
//!   already has writes nothing (W4-EVT-3: Django featured an event for the
//!   text "false" and logged a change that did not happen).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::Utc;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, boolean_field};
use platform::paged::List;
use platform::pagination::query_last;
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use serde_json::json;

use super::{Tier, approve, own_event, reason, reason_required, reject};
use crate::EventsState;
use crate::dash::browse::{Lister, ORGANISER_SEARCH};
use crate::dash::history::{self, action, change};
use crate::dash::status::{self, is_pending};
use crate::dash::{load, not_found, people};
use crate::public::SORT;
use crate::rows::{EventRow, FROM, SELECT};

/// `GET admin/`.
pub async fn list(State(st): State<EventsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::EventReview).await?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    for (key, column) in [
        ("status", "e.status"),
        ("organiser_type", "e.organiser_type"),
        ("created_by", "e.created_by"),
        ("scope", "e.scope"),
    ] {
        if let Some(v) = query_last(raw, key).filter(|v| !v.is_empty()) {
            w.and(format!("{column} = ?"), [Arg::Str(v)]);
        }
    }
    if let Some(v) = query_last(raw, "is_featured").filter(|v| !v.is_empty()) {
        w.and("e.is_featured = ?", [Arg::Bool(v.to_lowercase() == "true")]);
    }
    w.search(&ORGANISER_SEARCH, query_last(raw, "search").filter(|s| !s.is_empty()).as_deref());
    let select = format!("{SELECT} {FROM}");
    let list = List { count_from: FROM, select: &select, sort: SORT, tiebreak: "e.id", default_order: "e.id" };
    let page = list.fetch::<EventRow>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let karma = people::karma(&mut *st.core.pool.acquire().await?, user.id()).await?;
    Lister { user_id: user.id(), karma, all_links: true }.respond(&st.core, &page, None).await
}

/// `POST admin/{id}/approve/`.
pub async fn approve_event(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::EventReview).await?;
    let mut tx = st.core.pool.begin().await?;
    let ev = load(&mut tx, &id, true, true).await?.ok_or_else(not_found)?;
    let Some(next) = status::admin_next(&ev.status, &ev.organiser_type) else {
        return Err(ApiError::bad(format!("Event is not in a pending state (current: {}).", ev.status)));
    };
    if let Some(refused) = own_event(&ev.created_by, user.id()) {
        return Ok(refused);
    }
    let to = status::terminal(next, ev.start_datetime, ev.end_datetime, Utc::now().naive_utc());
    approve(&st.core, tx, &ev, user.id(), Tier::Admin, to).await?;
    let text = format!("Event approved: {} → {to}.", ev.status);
    Ok(envelope::ok_with(&Message::general(text), &json!({ "id": ev.id, "status": to })))
}

/// `POST admin/{id}/reject/`.
pub async fn reject_event(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::EventReview).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let ev = load(&mut tx, &id, true, true).await?.ok_or_else(not_found)?;
    if !is_pending(&ev.status) {
        return Err(ApiError::bad(format!("Event is not in a pending state (current: {}).", ev.status)));
    }
    let reason = reason(&body);
    reason_required(&reason)?;
    reject(&st.core, tx, &ev, user.id(), Tier::Admin, &reason).await?;
    let text = format!("Event rejected (was: {}).", ev.status);
    Ok(envelope::ok_with(&Message::general(text), &json!({ "id": ev.id, "status": "rejected", "reason": reason })))
}

/// `PATCH admin/{id}/feature/`.
pub async fn feature(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::EventReview).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let ev = load(&mut tx, &id, true, true).await?.ok_or_else(not_found)?;
    let wanted = match body.get("is_featured") {
        Some(v) => boolean_field(v, false).map_err(ApiError::bad)?.unwrap_or(!ev.is_featured),
        None => !ev.is_featured,
    };
    if wanted != ev.is_featured {
        sqlx::query("UPDATE events SET is_featured = ?, updated_by = ?, updated_at = ? WHERE id = ?")
            .bind(wanted)
            .bind(user.id())
            .bind(platform::time::now_micros())
            .bind(&ev.id)
            .execute(&mut *tx)
            .await?;
        let kind = if wanted { action::FEATURED } else { action::UNFEATURED };
        let changes = json!({ "Featured": change(json!(ev.is_featured), json!(wanted)) });
        history::write(&mut tx, &ev.id, user.id(), kind, Some(changes), None).await?;
        let entry = Entry {
            action: Action::EventUpdate,
            actor_id: user.id(),
            subject_id: Some(&ev.created_by),
            ig_id: None,
            entity_name: "events",
            entity_id: &ev.id,
            old_data: Some(json!({ "is_featured": ev.is_featured })),
            new_data: Some(json!({ "is_featured": wanted })),
            remarks: None,
        };
        audit::record(&mut tx, entry).await?;
    }
    tx.commit().await?;
    let text = format!("Event has been {}.", if wanted { "featured" } else { "unfeatured" });
    Ok(envelope::ok_with(&Message::general(text), &json!({ "id": ev.id, "is_featured": wanted })))
}
