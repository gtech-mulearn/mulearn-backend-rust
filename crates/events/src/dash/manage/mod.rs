//! `dashboard/events/manage/` (`ManageEventListCreateAPI`,
//! `ManageEventDetailAPI`, `ManageEventPublishAPI`, `manage_views.py`):
//! the caller's events ([`list`]), create ([`create`]), the manager's
//! detail, edits and cancel ([`edit`]) and publish ([`publish`]).
//!
//! A manager (M) is [`access::manages`], or holds `event.view_any` (reads)
//! or `event.manage_any` (writes); the others are told
//! "You do not have permission to manage this event.". Managers also see
//! cancelled events.

pub mod create;
pub mod edit;
pub mod list;
pub mod publish;

use std::sync::Arc;

use axum::response::Response;
use platform::Core;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::Permission;
use platform::permission::{RoleSet, role};
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::access::{self, Scopes};
use super::organizer::{MENTOR, holds};
use super::{history, load, load_detail, not_found, people};
use crate::detail::{self, Seen, Shape};
use crate::rows::EventRow;

/// The refusal of a caller who does not manage the event.
pub const NOT_MANAGER: &str = "You do not have permission to manage this event.";

/// The event `id` (cancelled ones too) when the caller manages it or holds
/// `action` (`event.view_any`, `event.manage_any`), with their roles; locked
/// when `lock`.
///
/// # Errors
/// 400 "Event not found." or [`NOT_MANAGER`].
pub async fn managed(
    core: &Core,
    conn: &mut MySqlConnection,
    user: &AuthUser,
    (id, live, lock): (&str, bool, bool),
    action: Permission,
) -> ApiResult<(EventRow, Arc<RoleSet>)> {
    managed_as(core, conn, user, (id, live, lock), action, NOT_MANAGER).await
}

/// [`managed`] with another refusal: the co-owner and collaborator routes
/// say "Permission denied.". `at` is the event id, `live` and `lock`.
///
/// # Errors
/// 400 "Event not found." or `refusal`.
pub async fn managed_as(
    core: &Core,
    conn: &mut MySqlConnection,
    user: &AuthUser,
    (id, live, lock): (&str, bool, bool),
    action: Permission,
    refusal: &str,
) -> ApiResult<(EventRow, Arc<RoleSet>)> {
    let ev = load(conn, id, live, lock).await?.ok_or_else(not_found)?;
    let roles = core.permissions.roles(user.id()).await?;
    if !core.permissions.everywhere(user, action).await? && !access::manages(conn, user.id(), &ev.id).await? {
        return Err(ApiError::bad(refusal));
    }
    Ok((ev, roles))
}

/// A mentor holding no other event role (`MANAGEABLE_ROLES` without
/// Mentor), whose writes are bound to their tiers.
pub fn mentor_only(roles: &RoleSet) -> bool {
    holds(roles, MENTOR)
        && !platform::permission::Permission::EventCreate.rule().grant.everywhere.iter().any(|t| holds(roles, t))
}

/// The plain payload of a body (`_querydict_to_plain_dict`): one value
/// per key.
pub fn payload(body: &Body) -> Map<String, Value> {
    body.keys().filter_map(|k| body.get(k).map(|v| (k.to_owned(), v.clone()))).collect()
}

/// A body value as Python reads `payload.get(key)`: its text when truthy.
fn sent(payload: &Map<String, Value>, key: &str) -> Option<String> {
    payload.get(key).filter(|v| platform::py::truthy(v)).map(platform::py::to_str)
}

/// The mentor-only checks of create (`verb` "create") and edit ("manage"),
/// against the organiser the body asks for (or the event's).
///
/// # Errors
/// 400 with Django's texts.
pub async fn mentor_tiers(
    conn: &mut MySqlConnection,
    user_id: &str,
    payload: &Map<String, Value>,
    current: Option<&EventRow>,
    verb: &str,
) -> ApiResult<()> {
    let scopes = Scopes::of(conn, user_id).await?;
    if scopes.is_empty() {
        return Err(ApiError::bad("Active mentor profile not found."));
    }
    let kind = match payload.get("organiser_type") {
        Some(v) => Some(platform::py::to_str(v)),
        None => current.map(|e| e.organiser_type.clone()),
    };
    let only = |what: &str, kind: &str| ApiError::bad(format!("{what} Mentors can only {verb} {kind} events."));
    match kind.as_deref() {
        Some("campus_ig") if !scopes.any("CAMPUS_MENTOR") => Err(only("Campus", "Campus IG")),
        Some("company") if !scopes.any("COMPANY_MENTOR") => Err(only("Company", "Company")),
        Some("global_ig") if !scopes.any("IG_MENTOR") => Err(only("IG", "Global IG")),
        Some("global_ig") => {
            let ig = match payload.get("organiser_ig") {
                Some(_) => sent(payload, "organiser_ig"),
                None => current.and_then(|e| e.organiser_ig_id.clone()),
            };
            let Some(ig) = ig else { return Err(ApiError::bad("organiser_ig is required.")) };
            if access::mentors_ig(conn, user_id, Some(&ig)).await? {
                Ok(())
            } else {
                Err(ApiError::bad(format!("You are not authorized to {verb} events for this Interest Group.")))
            }
        }
        Some("campus_ig" | "company") => Ok(()),
        _ => Err(ApiError::bad(format!("This mentor tier is not authorized to {verb} events yet."))),
    }
}

/// The organisations the caller acts for as a company
/// (`_get_user_company_org_ids`): owned or co-administered verified
/// companies, and company grants for a mentor.
async fn company_orgs(conn: &mut MySqlConnection, user_id: &str, roles: &RoleSet) -> sqlx::Result<Vec<String>> {
    let mut orgs = access::owned_company_orgs(conn, user_id).await?;
    if holds(roles, MENTOR) {
        let scopes = Scopes::of(conn, user_id).await?;
        orgs.extend(scopes.ids("COMPANY_MENTOR").into_iter().map(str::to_owned));
    }
    Ok(orgs)
}

/// The company and campus checks of create and edit: a company event names
/// a company the caller acts for, a campus event a campus they belong to
/// (Admins skip both; `_validate_campus_event_ownership`).
///
/// # Errors
/// 400 with Django's texts.
pub async fn organiser_checks(
    conn: &mut MySqlConnection,
    user_id: &str,
    roles: &RoleSet,
    payload: &Map<String, Value>,
    current: Option<&EventRow>,
    verb: &str,
) -> ApiResult<()> {
    let admin = roles.contains(role::ADMINS);
    let kind = match payload.get("organiser_type") {
        Some(v) => Some(platform::py::to_str(v)),
        None => current.map(|e| e.organiser_type.clone()),
    };
    let org = match payload.get("organiser_org") {
        Some(_) => sent(payload, "organiser_org"),
        None => current.and_then(|e| e.organiser_org_id.clone()),
    };
    if kind.as_deref() == Some("company") {
        let Some(org) = &org else { return Err(ApiError::bad("organiser_org is required for Company events.")) };
        if !admin && !company_orgs(conn, user_id, roles).await?.contains(org) {
            return Err(ApiError::bad(format!("You are not authorized to {verb} events for this company.")));
        }
    }
    if !admin && kind.as_deref() == Some("campus") {
        let Some(org) = &org else { return Err(ApiError::bad("A target campus is required for campus events.")) };
        if !access::campus_member(conn, user_id, Some(org)).await? {
            return Err(ApiError::bad("You are not authorized to create events for this campus."));
        }
    }
    Ok(())
}

/// The edit history of the manager's detail (`EventLogSerializer`), newest
/// first.
async fn edit_history(core: &Core, event_id: &str) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<(String, String, String, chrono::NaiveDateTime)> = sqlx::query_as(
        "SELECT id, edited_by, CAST(changed_fields AS CHAR), edited_at FROM events_log
          WHERE event_id = ? ORDER BY edited_at DESC, id DESC",
    )
    .bind(event_id)
    .fetch_all(&core.pool)
    .await?;
    let editors: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
    let users = people::minimal(core, &editors).await?;
    Ok(rows
        .iter()
        .map(|(id, by, fields, at)| {
            let cf: Value = serde_json::from_str(fields).unwrap_or(Value::Null);
            let (action, changes, details) = history::entry_fields(&cf);
            let empty = json!({});
            let summary = history::summary(&action, &changes, if details.is_null() { &empty } else { &details });
            json!({
                "id": id,
                "action": action,
                "edited_by": people::of(&users, Some(by)),
                "summary": summary,
                "changes": changes,
                "details": details,
                "edited_at": platform::time::drf_datetime(*at),
            })
        })
        .collect())
}

/// The event detail a manager reads (`EventDetailSerializer`), with every
/// collaborator and the edit history on the manage view, under `message`.
///
/// # Errors
/// A failed query; 400 when the event is gone.
pub async fn detail_response(
    core: &Core,
    user_id: &str,
    id: &str,
    manage_view: bool,
    message: &str,
) -> ApiResult<Response> {
    let mut conn = core.pool.acquire().await?;
    let row = load_detail(&mut conn, id, false).await?.ok_or_else(not_found)?;
    let karma = people::karma(&mut conn, user_id).await?;
    let interested: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM events_interest WHERE event_id = ? AND user_id = ?)")
            .bind(id)
            .bind(user_id)
            .fetch_one(&mut *conn)
            .await?;
    drop(conn);
    let shape =
        Shape { viewer: Some(Seen { karma, interested }), people: true, all_collaborators: manage_view, links: true };
    let mut body = detail::build(core, &row, shape).await?;
    if manage_view {
        body["edit_history"] = Value::Array(edit_history(core, id).await?);
    }
    Ok(envelope::ok_with(&Message::general(message), &body))
}
