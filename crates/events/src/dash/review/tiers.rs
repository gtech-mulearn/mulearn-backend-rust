//! `POST dashboard/events/{mentor,campus,company}/{id}/{approve,reject}/`
//! (`MentorEvent…`, `CampusEvent…`, `CompanyEvent…API`, `manage_views.py`).
//!
//! - **Mentor**: the Mentor title, and an active mentor with a
//!   campus-mentor grant for the event's campus (campus IG events, which
//!   move on to the campus) or an IG-mentor grant and an active mentor link
//!   to the organising IG (global IG events, which move on to the Admins).
//! - **Campus**: a campus title and a verified, non-alumni link to the
//!   event's campus, or `event.review`; a campus event is published,
//!   a campus IG event moves on to the Admins.
//! - **Company**: the owner or an accepted co-admin of the organising
//!   company, or `event.review`; the event moves on to the Admins.
//!
//! Every refusal is Django's 400 text, but self-approval (403).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::Utc;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::permission::Permission;

use super::{CAMPUS_TIER, Tier, approve, mentor_reach, own_event, reason, reason_required, reject};
use crate::EventsState;
use crate::dash::status::{self, PENDING_CAMPUS, PENDING_MENTOR};
use crate::dash::{access, load, not_found};
use crate::rows::EventRow;

const APPROVED: &str = "Event approved successfully.";
const REJECTED: &str = "Event rejected successfully.";

type Tx<'a> = sqlx::Transaction<'a, sqlx::MySql>;

/// Opens the transaction and locks the live event.
async fn locked<'a>(st: &'a EventsState, id: &str) -> ApiResult<(Tx<'a>, EventRow)> {
    let mut tx = st.core.pool.begin().await?;
    let ev = load(&mut tx, id, true, true).await?.ok_or_else(not_found)?;
    Ok((tx, ev))
}

fn pending(ev: &EventRow, wanted: &str, text: &str) -> ApiResult<()> {
    if ev.status == wanted { Ok(()) } else { Err(ApiError::bad(text)) }
}

/// The mentor tier up to its decision: the next status of an approval.
async fn mentor_checks<'a>(
    st: &'a EventsState,
    user: &AuthUser,
    id: &str,
    verb: &str,
) -> ApiResult<(Tx<'a>, EventRow, &'static str)> {
    if !st.core.permissions.roles(user.id()).await?.contains("Mentor") {
        return Err(ApiError::bad("Mentor role required."));
    }
    let (mut tx, ev) = locked(st, id).await?;
    pending(&ev, PENDING_MENTOR, "Event is not pending mentor approval.")?;
    let to = mentor_reach(&mut tx, user.id(), &ev).await?.map_err(|r| ApiError::bad(r.text(verb)))?;
    Ok((tx, ev, to))
}

/// `POST mentor/{id}/approve/`.
pub async fn mentor_approve(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let (tx, ev, to) = mentor_checks(&st, &user, &id, "approve").await?;
    if let Some(refused) = own_event(&ev.created_by, user.id()) {
        return Ok(refused);
    }
    approve(&st.core, tx, &ev, user.id(), Tier::Mentor, to).await?;
    Ok(envelope::ok_message(APPROVED))
}

/// `POST mentor/{id}/reject/`.
pub async fn mentor_reject(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let (tx, ev, _) = mentor_checks(&st, &user, &id, "reject").await?;
    let reason = reason(&body);
    reason_required(&reason)?;
    reject(&st.core, tx, &ev, user.id(), Tier::Mentor, &reason).await?;
    Ok(envelope::ok_message(REJECTED))
}

/// The campus tier up to its decision.
async fn campus_checks<'a>(
    st: &'a EventsState,
    user: &AuthUser,
    id: &str,
    verb: &str,
) -> ApiResult<(Tx<'a>, EventRow)> {
    let roles = st.core.permissions.roles(user.id()).await?;
    let reviewer = st.core.permissions.everywhere(user, Permission::EventReview).await?;
    if !reviewer && !CAMPUS_TIER.iter().any(|t| roles.contains(t)) {
        return Err(ApiError::bad("Campus lead or enabler role required."));
    }
    let (mut tx, ev) = locked(st, id).await?;
    pending(&ev, PENDING_CAMPUS, "Event is not pending campus approval.")?;
    if !reviewer && !access::campus_member(&mut tx, user.id(), ev.scope_org_id.as_deref()).await? {
        return Err(ApiError::bad(format!("You are not authorized to {verb} events for this campus.")));
    }
    Ok((tx, ev))
}

/// `POST campus/{id}/approve/`.
pub async fn campus_approve(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let (tx, ev) = campus_checks(&st, &user, &id, "approve").await?;
    if let Some(refused) = own_event(&ev.created_by, user.id()) {
        return Ok(refused);
    }
    let to = status::terminal(
        status::campus_next(&ev.organiser_type),
        ev.start_datetime,
        ev.end_datetime,
        Utc::now().naive_utc(),
    );
    approve(&st.core, tx, &ev, user.id(), Tier::Campus, to).await?;
    Ok(envelope::ok_message(APPROVED))
}

/// `POST campus/{id}/reject/`.
pub async fn campus_reject(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let (tx, ev) = campus_checks(&st, &user, &id, "reject").await?;
    let reason = reason(&body);
    reason_required(&reason)?;
    reject(&st.core, tx, &ev, user.id(), Tier::Campus, &reason).await?;
    Ok(envelope::ok_message(REJECTED))
}

/// The company tier's event checks (before ownership).
async fn company_event<'a>(st: &'a EventsState, id: &str) -> ApiResult<(Tx<'a>, EventRow)> {
    let (tx, ev) = locked(st, id).await?;
    if ev.organiser_type != "company" {
        return Err(ApiError::bad("This event is not a company event."));
    }
    pending(&ev, PENDING_MENTOR, "Event is not pending owner approval.")?;
    Ok((tx, ev))
}

/// Refuses a caller who neither owns the company nor holds `event.review`.
async fn company_owner(st: &EventsState, tx: &mut Tx<'_>, user: &AuthUser, ev: &EventRow, verb: &str) -> ApiResult<()> {
    let admin = st.core.permissions.everywhere(user, Permission::EventReview).await?;
    if admin || access::owns_company(tx, user.id(), ev.organiser_org_id.as_deref()).await? {
        Ok(())
    } else {
        Err(ApiError::bad(format!("You are not authorized to {verb} events for this company.")))
    }
}

/// `POST company/{id}/approve/`.
pub async fn company_approve(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let (mut tx, ev) = company_event(&st, &id).await?;
    if let Some(refused) = own_event(&ev.created_by, user.id()) {
        return Ok(refused);
    }
    company_owner(&st, &mut tx, &user, &ev, "approve").await?;
    approve(&st.core, tx, &ev, user.id(), Tier::Company, status::PENDING_ADMIN).await?;
    Ok(envelope::ok_message(APPROVED))
}

/// `POST company/{id}/reject/`.
pub async fn company_reject(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let (mut tx, ev) = company_event(&st, &id).await?;
    company_owner(&st, &mut tx, &user, &ev, "reject").await?;
    let reason = reason(&body);
    reason_required(&reason)?;
    reject(&st.core, tx, &ev, user.id(), Tier::Company, &reason).await?;
    Ok(envelope::ok_message(REJECTED))
}
