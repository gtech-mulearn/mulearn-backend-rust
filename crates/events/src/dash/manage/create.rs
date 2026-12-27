//! `POST dashboard/events/manage/`: create a draft event
//! (`ManageEventListCreateAPI.post`).
//!
//! The caller needs `event.create`, a `CampusIGLead` title or the Mentor
//! role, else 400 "You do not have permission to create events.". A mentor
//! with no other event role is bound to their tiers ([`mentor_tiers`]).
//! Then, as Django: the images, the company and campus checks, a campus IG
//! event's campus (the creator's), the form. Then, without
//! `event.organise_any`, the caller must hold the organiser they name, as
//! `meta/organizer-options/` lists it, or 403. `is_featured` needs
//! `event.review`.
//!
//! The event is written as a draft with an `EVENT_CREATED` history row
//! (W4-EVT-4) and an `EVENT_CREATE` audit row, then answered as the detail.

use axum::extract::{Request, State};
use axum::response::Response;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::form::multipart;
use platform::permission::{Access, Permission, RoleSet};
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::{detail_response, mentor_only, mentor_tiers, organiser_checks, payload};
use crate::EventsState;
use crate::dash::form::{self, Draft, Val};
use crate::dash::history::{self, action};
use crate::dash::images;
use crate::dash::organizer::{Authority, MENTOR, codes, creator_campus, holds};

/// The image parts of a create or edit body.
pub const IMAGE_PARTS: [&str; 2] = ["cover_image", "banner_image"];

/// The organiser a draft names: type (`admin` when unsent), IG,
/// organisation.
pub fn organiser(d: &Draft) -> (String, Option<String>, Option<String>) {
    let text = |name: &str| d.get(name).and_then(Val::text).map(str::to_owned);
    (text("organiser_type").unwrap_or_else(|| "admin".into()), text("organiser_ig"), text("organiser_org"))
}

/// Refuses a non-Admin who does not hold the organiser the draft names.
///
/// # Errors
/// 403 with the organiser's text.
pub async fn hold_organiser(
    conn: &mut MySqlConnection,
    user_id: &str,
    reach: (&RoleSet, bool),
    d: &Draft,
) -> ApiResult<()> {
    let (kind, ig, org) = organiser(d);
    let authority = Authority::of(conn, user_id, reach).await?;
    if authority.allows(&kind, ig.as_deref(), org.as_deref()) {
        Ok(())
    } else {
        Err(ApiError::Forbidden(Authority::refusal(&kind)))
    }
}

/// Stamps a campus IG event's campus (the creator's).
async fn campus_ig_scope(
    conn: &mut MySqlConnection,
    user_id: &str,
    any: bool,
    p: &mut Map<String, Value>,
) -> ApiResult<()> {
    if p.get("organiser_type").and_then(Value::as_str) != Some("campus_ig") {
        return Ok(());
    }
    if any {
        if !p.get("scope_org").is_some_and(platform::py::truthy) {
            let campus = creator_campus(conn, user_id).await?;
            p.insert("scope_org".into(), campus.map_or(Value::Null, Value::String));
        }
        return Ok(());
    }
    let campus =
        creator_campus(conn, user_id).await?.ok_or_else(|| ApiError::bad("You are not associated with a campus."))?;
    p.insert("scope_org".into(), Value::String(campus));
    Ok(())
}

/// Checks and writes the event; its id.
async fn write(st: &EventsState, user: &AuthUser, roles: &RoleSet, mut p: Map<String, Value>) -> ApiResult<String> {
    let permissions = &st.core.permissions;
    let any = permissions.everywhere(user, Permission::EventOrganiseAny).await?;
    let as_mulearn = permissions.everywhere(user, Permission::EventOrganiseAsMulearn).await?;
    let reviewer = permissions.everywhere(user, Permission::EventReview).await?;
    let mut tx = st.core.pool.begin().await?;
    organiser_checks(&mut tx, user.id(), (roles, any), &p, None, "create").await?;
    campus_ig_scope(&mut tx, user.id(), any, &mut p).await?;
    if !reviewer {
        p.remove("is_featured");
    }
    let draft = form::check(&mut tx, &p, None, false).await?.map_err(platform::form::Errors::into_general_error)?;
    if !any {
        hold_organiser(&mut tx, user.id(), (roles, as_mulearn), &draft).await?;
    }
    let id = uuid::Uuid::new_v4().to_string();
    form::save::insert(&mut tx, &id, &draft, user.id()).await?;
    history::write(&mut tx, &id, user.id(), action::CREATED, None, None).await?;
    let (kind, _, _) = organiser(&draft);
    let title = draft.get("title").and_then(Val::text).unwrap_or_default();
    let entry = Entry {
        action: Action::EventCreate,
        actor_id: user.id(),
        subject_id: None,
        ig_id: None,
        entity_name: "events",
        entity_id: &id,
        old_data: None,
        new_data: Some(json!({ "title": title, "status": "draft", "organiser_type": kind })),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    Ok(id)
}

/// `POST dashboard/events/manage/`.
pub async fn create(State(st): State<EventsState>, user: AuthUser, req: Request) -> ApiResult<Response> {
    let core = &st.core;
    let roles = core.permissions.roles(user.id()).await?;
    let access = core.permissions.access(&user, Permission::EventCreate).await?;
    let campus_ig_lead = !codes(&roles, platform::permission::role::IG_CAMPUS_LEAD_SUFFIX).is_empty();
    if matches!(access, Access::Nowhere) && !campus_ig_lead && !holds(&roles, MENTOR) {
        return Err(ApiError::bad("You do not have permission to create events."));
    }
    let (body, uploads) = multipart::read_files(req, &IMAGE_PARTS).await?;
    let mut p = payload(&body);
    if mentor_only(&roles) {
        let mut conn = core.pool.acquire().await?;
        mentor_tiers(&mut conn, user.id(), &p, None, "create").await?;
    }
    images::parse_tags(&mut p)?;
    let files = images::merge(core, &mut p, &uploads, None).await?;
    match write(&st, &user, &roles, p).await {
        Ok(id) => {
            files.keep();
            detail_response(core, user.id(), &id, false, "Event created successfully.").await
        }
        Err(e) => {
            files.discard().await;
            Err(e)
        }
    }
}
