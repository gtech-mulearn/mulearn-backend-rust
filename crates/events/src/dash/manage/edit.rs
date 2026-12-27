//! `dashboard/events/manage/{id}/` (`ManageEventDetailAPI`): the manager's
//! detail with the edit history (GET), edits (PUT, PATCH) and cancel
//! (DELETE).
//!
//! **Edits** follow Django's order: the manager check, "Cannot edit a
//! cancelled event.", the images, the mentor tiers, the company and campus
//! checks, a campus IG event's campus pinned to its creator's, the form.
//! Without `event.organise_any`, a caller who changes the organiser must
//! hold the new one; only
//! `event.review` sets `is_featured`. The change list is logged as
//! `EVENT_UPDATED`, with an `EVENT_UPDATE` audit row.
//!
//! The status is then settled against the clock. An event moved back into
//! a live state, or a live event whose title, description, links, karma
//! gate, scope or organiser someone without `event.review` changed, is
//! routed as a fresh publish would be (an `event.review` publish needs no
//! review); a new review stage is told to its approvers.
//!
//! **Cancel** marks the event cancelled and deleted, logs it (no audit row,
//! as in Django), tells the interested users and unlinks the notifications
//! that pointed at it.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Errors, multipart};
use platform::permission::Permission;
use platform::permission::{RoleSet, role};
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::create::{IMAGE_PARTS, hold_organiser};
use super::{detail_response, managed, mentor_only, mentor_tiers, organiser_checks, payload};
use crate::EventsState;
use crate::dash::access::{self, Organiser};
use crate::dash::form::{self, Draft, Val, save};
use crate::dash::history::{self, action, change};
use crate::dash::images;
use crate::dash::notice::{self, About};
use crate::dash::organizer::{creator_campus, holds};
use crate::dash::status::{self, CANCELLED, COMPLETED, ONGOING, PUBLISHED};
use crate::dash::{load, occurrence};
use crate::rows::EventRow;

/// `GET manage/{id}/`.
pub async fn detail(State(st): State<EventsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let (ev, _) = managed(&st.core, &mut conn, &user, (&id, false, false), Permission::EventViewAny).await?;
    drop(conn);
    detail_response(&st.core, user.id(), &ev.id, true, "Event detail retrieved.").await
}

/// The place of a live state in time (`_TERMINAL_ORDER`).
fn order(status: &str) -> Option<u8> {
    match status {
        PUBLISHED => Some(0),
        ONGOING => Some(1),
        COMPLETED => Some(2),
        _ => None,
    }
}

/// The settled status after an edit of `before` into `after`, given
/// whether a reviewed field changed and the caller's standing for a fresh
/// route.
///
/// ```
/// use events::dash::manage::edit::settle;
/// let t = |h| chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(h, 0, 0).unwrap();
/// // a completed event moved into the future is routed again
/// assert_eq!(settle("completed", t(10), t(12), t(9), false, "pending_approval"), "pending_approval");
/// // forward drift needs no review
/// assert_eq!(settle("published", t(10), t(12), t(11), false, "pending_approval"), "ongoing");
/// // a reviewed change of a live event is routed again
/// assert_eq!(settle("published", t(10), t(12), t(9), true, "pending_approval"), "pending_approval");
/// assert_eq!(settle("draft", t(10), t(12), t(13), true, "published"), "draft");
/// ```
pub fn settle(
    before: &str,
    start: chrono::NaiveDateTime,
    end: chrono::NaiveDateTime,
    now: chrono::NaiveDateTime,
    reviewed: bool,
    routed: &'static str,
) -> String {
    let Some(was) = order(before) else { return before.to_owned() };
    let resettled = status::terminal(PUBLISHED, start, end, now);
    let revival = order(resettled).is_some_and(|r| r < was);
    if revival || (reviewed && matches!(before, PUBLISHED | ONGOING)) {
        status::terminal(routed, start, end, now).to_owned()
    } else {
        resettled.to_owned()
    }
}

/// The organiser of the event after the draft, for the authority check.
fn effective(ev: &EventRow, d: &Draft) -> Draft {
    let mut out = Draft::default();
    let pick = |name: &'static str, stored: Option<&str>| match d.get(name) {
        Some(v) => v.clone(),
        None => Val::Text(stored.map(str::to_owned)),
    };
    out.set("organiser_type", pick("organiser_type", Some(&ev.organiser_type)));
    out.set("organiser_ig", pick("organiser_ig", ev.organiser_ig_id.as_deref()));
    out.set("organiser_org", pick("organiser_org", ev.organiser_org_id.as_deref()));
    out
}

/// The route a fresh publish of `e` by the caller would take; `reviewer`
/// (`event.review`) publishes without a review.
async fn routed(
    conn: &mut MySqlConnection,
    user_id: &str,
    (roles, reviewer): (&RoleSet, bool),
    e: &EventRow,
) -> sqlx::Result<&'static str> {
    let campus_title =
        [role::CAMPUS_LEAD, role::ZONAL_CAMPUS_LEAD, role::DISTRICT_CAMPUS_LEAD].iter().any(|t| holds(roles, t));
    let o = Organiser {
        kind: &e.organiser_type,
        ig: e.organiser_ig_id.as_deref(),
        org: e.organiser_org_id.as_deref(),
        scope_org: e.scope_org_id.as_deref(),
    };
    let s = access::standing(conn, user_id, reviewer, campus_title, o).await?;
    Ok(status::decide(&e.organiser_type, s))
}

/// Checks and writes an edit; commits.
async fn apply(
    st: &EventsState,
    user: &AuthUser,
    roles: &RoleSet,
    id: &str,
    mut p: Map<String, Value>,
    partial: bool,
) -> ApiResult<()> {
    let core = &st.core;
    let any = core.permissions.everywhere(user, Permission::EventOrganiseAny).await?;
    let reviewer = core.permissions.everywhere(user, Permission::EventReview).await?;
    let mut tx = core.pool.begin().await?;
    let ev = load(&mut tx, id, false, true).await?.ok_or_else(crate::dash::not_found)?;
    if mentor_only(roles) {
        mentor_tiers(&mut tx, user.id(), &p, Some(&ev), "manage").await?;
    }
    organiser_checks(&mut tx, user.id(), (roles, any), &p, Some(&ev), "manage").await?;
    let kind = p.get("organiser_type").map_or_else(|| ev.organiser_type.clone(), platform::py::to_str);
    if kind == "campus_ig"
        && let Some(campus) = creator_campus(&mut tx, &ev.created_by).await?
    {
        p.insert("scope_org".into(), Value::String(campus));
    }
    if !reviewer {
        p.remove("is_featured");
    }
    let draft = form::check(&mut tx, &p, Some(&ev), partial).await?.map_err(Errors::into_general_error)?;
    let changed = save::changed(&ev, &draft);
    let fields: Vec<&str> = changed.iter().map(|c| c.0).collect();
    if !any && fields.iter().any(|f| matches!(*f, "organiser_type" | "organiser_ig" | "organiser_org")) {
        let as_mulearn = core.permissions.everywhere(user, Permission::EventOrganiseAsMulearn).await?;
        hold_organiser(&mut tx, user.id(), (roles, as_mulearn), &effective(&ev, &draft)).await?;
    }
    save::update(&mut tx, &ev, &draft, user.id()).await?;
    let diff = save::diff(&changed);
    if !diff.is_empty() {
        history::write(&mut tx, &ev.id, user.id(), action::UPDATED, Some(Value::Object(diff.clone())), None).await?;
    }
    let after = load(&mut tx, id, false, false).await?.ok_or_else(crate::dash::not_found)?;
    let route = if order(&ev.status).is_some() {
        routed(&mut tx, user.id(), (roles, reviewer), &after).await?
    } else {
        PUBLISHED
    };
    let now = chrono::Utc::now().naive_utc();
    let reviewed = !reviewer && save::reviewed(&fields);
    let settled = settle(&ev.status, after.start_datetime, after.end_datetime, now, reviewed, route);
    let mut out = Outbox::new(core);
    if settled != after.status {
        sqlx::query("UPDATE events SET status = ? WHERE id = ?").bind(&settled).bind(&ev.id).execute(&mut *tx).await?;
        let occ = occurrence(&ev.id, after.updated_at);
        notice::next_approver(&mut tx, &mut out, user.id(), &About::of(&after, &settled, &occ)).await?;
    }
    if !diff.is_empty() || settled != ev.status {
        let entry = Entry {
            action: Action::EventUpdate,
            actor_id: user.id(),
            subject_id: Some(&ev.created_by),
            ig_id: None,
            entity_name: "events",
            entity_id: &ev.id,
            old_data: Some(json!({ "status": ev.status })),
            new_data: Some(json!({ "status": settled, "changes": diff })),
            remarks: None,
        };
        audit::record(&mut tx, entry).await?;
    }
    out.commit(tx).await?;
    Ok(())
}

/// PUT and PATCH.
async fn update(st: EventsState, user: AuthUser, id: String, req: Request, partial: bool) -> ApiResult<Response> {
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    let (ev, roles) = managed(core, &mut conn, &user, (&id, false, false), Permission::EventManageAny).await?;
    drop(conn);
    if ev.status == CANCELLED {
        return Err(ApiError::bad(format!("Cannot edit a {} event.", ev.status)));
    }
    let (body, uploads) = multipart::read_files(req, &IMAGE_PARTS).await?;
    let mut p = payload(&body);
    images::parse_tags(&mut p)?;
    let files = images::merge(core, &mut p, &uploads, Some(&ev)).await?;
    if let Err(e) = apply(&st, &user, &roles, &ev.id, p, partial).await {
        files.discard().await;
        return Err(e);
    }
    files.keep();
    let mut conn = core.pool.acquire().await?;
    if let Some(after) = load(&mut conn, &ev.id, false, false).await? {
        images::replaced(core, &ev, &after).await;
    }
    drop(conn);
    detail_response(core, user.id(), &ev.id, false, "Event updated successfully.").await
}

/// `PUT manage/{id}/`.
pub async fn put(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    update(st, user, id, req, false).await
}

/// `PATCH manage/{id}/`.
pub async fn patch(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    update(st, user, id, req, true).await
}

/// `DELETE manage/{id}/`: cancel.
pub async fn cancel(State(st): State<EventsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let core = &st.core;
    let mut tx = core.pool.begin().await?;
    let (ev, _) = managed(core, &mut tx, &user, (&id, false, true), Permission::EventManageAny).await?;
    if ev.status == CANCELLED {
        return Err(ApiError::bad("Event is already cancelled."));
    }
    let now = platform::time::now_micros();
    sqlx::query("UPDATE events SET status = 'cancelled', deleted_at = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(user.id())
        .bind(now)
        .bind(&ev.id)
        .execute(&mut *tx)
        .await?;
    let changes = json!({ "Status": change(json!(ev.status), json!(CANCELLED)) });
    // No audit row: Django's cancel writes none.
    history::write(&mut tx, &ev.id, user.id(), action::CANCELLED, Some(changes), None).await?;
    let mut out = Outbox::new(core);
    let d = Dispatch::new(Kind::EventCancelled, Audience::EventInterested(&ev.id), json!({ "event_title": ev.title }))
        .about(&ev.id)
        .occurrence("1")
        .by(user.id());
    out.dispatch(&mut tx, &d).await?;
    let url = format!("/events/{}/", ev.id);
    for table in ["broadcast_notification", "notification"] {
        let sql = format!("UPDATE {table} SET url = NULL WHERE url = ?");
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&url).execute(&mut *tx).await?;
    }
    out.commit(tx).await?;
    Ok(envelope::ok_with(&Message::general("Event has been cancelled."), &json!({ "id": ev.id, "status": CANCELLED })))
}
