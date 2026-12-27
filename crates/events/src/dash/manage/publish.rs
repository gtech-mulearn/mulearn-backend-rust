//! `POST dashboard/events/manage/{id}/publish/` (`ManageEventPublishAPI`):
//! a draft or rejected event enters the review route its organiser and the
//! caller's standing give (`decide_publish_status`), settled against the
//! clock. A live event is announced to its audience, a pending one told to
//! its next approvers. The move is logged as `EVENT_PUBLISHED` with an
//! `EVENT_UPDATE` audit row.

use axum::extract::{Path, State};
use axum::response::Response;
use notify::dispatch::Outbox;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::permission::Permission;
use serde_json::json;

use super::managed;
use crate::EventsState;
use crate::dash::history::{self, action, change};
use crate::dash::notice::{self, About};
use crate::dash::status::{self, DRAFT, REJECTED};
use crate::dash::{load, occurrence};
use crate::rows::EventRow;

/// The empty ones of the fields a publish needs (`REQUIRED_FIELDS`; the
/// dates are never empty).
///
/// ```
/// use events::dash::manage::publish::missing;
/// assert_eq!(missing(&[("title", Some("t")), ("description", Some("")), ("venue_type", None)]), ["description", "venue_type"]);
/// ```
pub fn missing(fields: &[(&'static str, Option<&str>)]) -> Vec<&'static str> {
    fields.iter().filter(|(_, v)| v.is_none_or(str::is_empty)).map(|(n, _)| *n).collect()
}

/// The missing fields of `e`, in `REQUIRED_FIELDS` order.
fn missing_of(e: &EventRow) -> Vec<&'static str> {
    missing(&[
        ("title", Some(&e.title)),
        ("description", e.description.as_deref()),
        ("venue_type", Some(&e.venue_type)),
        ("organiser_type", Some(&e.organiser_type)),
    ])
}

/// `POST manage/{id}/publish/`.
pub async fn publish(State(st): State<EventsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let core = &st.core;
    let mut tx = core.pool.begin().await?;
    let (ev, roles) = managed(core, &mut tx, &user, (&id, true, true), Permission::EventManageAny).await?;
    if ev.status != DRAFT && ev.status != REJECTED {
        return Err(ApiError::bad(format!("Only draft or rejected events can be published (current: {}).", ev.status)));
    }
    let missing = missing_of(&ev);
    if !missing.is_empty() {
        return Err(ApiError::bad(format!("Cannot publish: missing fields: {}.", missing.join(", "))));
    }
    let campus_title = [
        platform::permission::role::CAMPUS_LEAD,
        platform::permission::role::ZONAL_CAMPUS_LEAD,
        platform::permission::role::DISTRICT_CAMPUS_LEAD,
    ]
    .iter()
    .any(|t| crate::dash::organizer::holds(&roles, t));
    let o = crate::dash::access::Organiser {
        kind: &ev.organiser_type,
        ig: ev.organiser_ig_id.as_deref(),
        org: ev.organiser_org_id.as_deref(),
        scope_org: ev.scope_org_id.as_deref(),
    };
    let reviewer = core.permissions.everywhere(&user, Permission::EventReview).await?;
    let standing = crate::dash::access::standing(&mut tx, user.id(), reviewer, campus_title, o).await?;
    let now = chrono::Utc::now().naive_utc();
    let to = status::terminal(status::decide(&ev.organiser_type, standing), ev.start_datetime, ev.end_datetime, now);
    let at = platform::time::now_micros();
    sqlx::query("UPDATE events SET status = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(to)
        .bind(user.id())
        .bind(at)
        .bind(&ev.id)
        .execute(&mut *tx)
        .await?;
    let changes = json!({ "Status": change(json!(ev.status), json!(to)) });
    history::write(&mut tx, &ev.id, user.id(), action::PUBLISHED, Some(changes), Some(json!({ "new_status": to })))
        .await?;
    let entry = Entry {
        action: Action::EventUpdate,
        actor_id: user.id(),
        subject_id: Some(&ev.created_by),
        ig_id: None,
        entity_name: "events",
        entity_id: &ev.id,
        old_data: Some(json!({ "status": ev.status })),
        new_data: Some(json!({ "status": to })),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    let after = load(&mut tx, &ev.id, true, false).await?.ok_or_else(crate::dash::not_found)?;
    let occ = occurrence(&ev.id, after.updated_at);
    let mut out = Outbox::new(core);
    notice::published(&mut tx, &mut out, user.id(), &About::of(&after, to, &occ)).await?;
    out.commit(tx).await?;
    let text = format!("Event submitted: status is now \"{to}\".");
    Ok(envelope::ok_with(&Message::general(&text), &json!({ "id": ev.id, "status": to })))
}
