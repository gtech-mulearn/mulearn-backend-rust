//! `dashboard/events/manage/{id}/collaborators/…`
//! (`ManageEventCollaboratorAPI`, `ManageEventCollaboratorRemoveAPI`,
//! `ManageEventCollaboratorAcceptAPI`, `ManageEventCollaboratorRejectAPI`,
//! `manage_views.py`): a manager lists, invites and removes the groups,
//! campuses, campus IGs and companies an event works with
//! ([`list`], [`invite`], [`remove`]); the invited side answers
//! ([`answer`]). [`responders`] decides who answers, and who is told.
//!
//! An invite names an entity that exists (W4-EVT-8: Django stored any id):
//! a group, a College or School, a Company organisation, or a group for a
//! campus IG, which needs an event with a campus. `role_label` and the
//! rejection `reason` keep to their columns, 100 and 500 characters
//! (W4-EVT-8: Django answered 500). Every change is logged in
//! `events_log` as Django logs it, with an `EVENT_UPDATE` audit row.

pub mod answer;
pub mod responders;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use notify::dispatch::{Audience, Dispatch, Kind, Outbox};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::Permission;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use self::responders::{Entity, event_campus, responders};
use super::history::{self, action};
use super::manage::managed_as;
use crate::EventsState;
use crate::connections::{self, COLLAB_COLUMNS, COLLAB_IN, COLLAB_TYPES, CollabRow};
use crate::rows::EventRow;

/// The refusal of a caller who does not manage the event.
pub const DENIED: &str = "Permission denied.";

/// A collaborator row with who invited it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Invite {
    /// The row.
    #[sqlx(flatten)]
    pub row: CollabRow,
    /// The inviter.
    pub created_by: String,
}

/// Loads collaborator `cid` of event `event_id`, locked.
///
/// # Errors
/// A failed query.
pub async fn load_invite(conn: &mut MySqlConnection, event_id: &str, cid: &str) -> sqlx::Result<Option<Invite>> {
    let sql = format!(
        "SELECT {COLLAB_COLUMNS}, ec.created_by FROM events_connection ec
         WHERE ec.id = ? AND ec.event_id = ? AND ec.entity_type IN {COLLAB_IN} FOR UPDATE"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(cid).bind(event_id).fetch_optional(conn).await
}

/// An entity as stored: its id, name and organisation type.
async fn lookup(conn: &mut MySqlConnection, kind: &str, id: &str) -> sqlx::Result<Option<(String, String, String)>> {
    let sql = match kind {
        "collab_ig" | "collab_campus_ig" => "SELECT id, name, '' FROM interest_group WHERE id = ?",
        "collab_campus" | "collab_company" => "SELECT id, title, org_type FROM organization WHERE id = ?",
        _ => return Ok(None),
    };
    sqlx::query_as(sql).bind(id).fetch_optional(conn).await
}

/// `_resolve_entity_name`: the group's name or organisation's title,
/// `Campus-IG ({id})` for a campus IG, the id when the entity is gone.
///
/// # Errors
/// A failed query.
pub async fn entity_name(conn: &mut MySqlConnection, kind: &str, id: &str) -> sqlx::Result<String> {
    if kind == "collab_campus_ig" {
        return Ok(format!("Campus-IG ({id})"));
    }
    Ok(lookup(conn, kind, id).await?.map_or_else(|| id.to_owned(), |(_, name, _)| name))
}

/// The stored id and name of the entity an invite names (W4-EVT-8).
async fn existing(conn: &mut MySqlConnection, ev: &EventRow, kind: &str, id: &str) -> ApiResult<(String, String)> {
    let found = lookup(conn, kind, id).await?;
    let fits = |org_type: &str| match kind {
        "collab_campus" => matches!(org_type, "College" | "School"),
        "collab_company" => org_type == "Company",
        _ => true,
    };
    let Some((id, name, _)) = found.filter(|(_, _, t)| fits(t)) else {
        let missing = match kind {
            "collab_campus" => "Campus not found.",
            "collab_company" => "Company not found.",
            _ => "Interest Group not found.",
        };
        return Err(ApiError::bad(missing));
    };
    if kind == "collab_campus_ig" {
        if event_campus(ev).is_none() {
            return Err(ApiError::bad("Campus IG invites are only for campus events."));
        }
        return Ok((id.clone(), format!("Campus-IG ({id})")));
    }
    Ok((id, name))
}

/// The 400 for text longer than its column (`max_length`).
///
/// ```
/// use events::dash::collab::fits;
/// assert!(fits("role_label", Some("é".repeat(100).as_str()), 100).is_ok());
/// assert!(fits("role_label", Some("x".repeat(101).as_str()), 100).is_err());
/// assert!(fits("reason", None, 500).is_ok());
/// ```
///
/// # Errors
/// `{field: ["Ensure this field has no more than {max} characters."]}`.
pub fn fits(field: &str, text: Option<&str>, max: usize) -> ApiResult<()> {
    if text.is_some_and(|t| t.chars().count() > max) {
        let mut fields = Map::new();
        fields.insert(field.into(), json!([format!("Ensure this field has no more than {max} characters.")]));
        return Err(ApiError::bad_fields(fields));
    }
    Ok(())
}

/// `request.data.get(key, '')` as text: `None` for JSON `null`.
pub fn text_or_blank(body: &Body, key: &str) -> Option<String> {
    match body.get(key) {
        None => Some(String::new()),
        Some(Value::Null) => None,
        Some(v) => Some(platform::py::to_str(v)),
    }
}

/// The `EVENT_UPDATE` audit row of a change to connection `conn_id`.
///
/// # Errors
/// A failed insert.
pub async fn audit_change(
    conn: &mut MySqlConnection,
    actor: &str,
    ev: &EventRow,
    conn_id: &str,
    old: Option<Value>,
    new: Option<Value>,
) -> sqlx::Result<()> {
    let entry = Entry {
        action: Action::EventUpdate,
        actor_id: actor,
        subject_id: Some(&ev.created_by),
        ig_id: None,
        entity_name: "events_connection",
        entity_id: conn_id,
        old_data: old,
        new_data: new,
        remarks: None,
    };
    audit::record(conn, entry).await.map(drop)
}

/// The [`responders`] of an invite of `kind` to `entity_id` on `ev`.
///
/// # Errors
/// A failed query.
pub async fn leads(
    conn: &mut MySqlConnection,
    ev: &EventRow,
    kind: &str,
    entity_id: &str,
) -> sqlx::Result<Vec<String>> {
    match Entity::of(kind, entity_id, event_campus(ev)) {
        Some(entity) => responders(conn, entity).await,
        None => Ok(Vec::new()),
    }
}

/// One collaborator as the serializer shows it.
///
/// # Errors
/// A failed query.
pub async fn show_one(core: &platform::Core, row: CollabRow) -> sqlx::Result<Value> {
    Ok(connections::show_all(core, &[row]).await?.pop().unwrap_or(Value::Null))
}

/// `GET manage/{id}/collaborators/`: every collaborator, pending and
/// rejected ones too, by when they were invited.
pub async fn list(State(st): State<EventsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    let (ev, _) = managed_as(core, &mut conn, &user, (&id, true, false), Permission::EventViewAny, DENIED).await?;
    let sql = format!(
        "SELECT {COLLAB_COLUMNS} FROM events_connection ec WHERE ec.event_id = ? AND ec.entity_type IN {COLLAB_IN}
         ORDER BY ec.created_at, ec.id"
    );
    let rows: Vec<CollabRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&ev.id).fetch_all(&mut *conn).await?;
    drop(conn);
    let shown = connections::show_all(core, &rows).await?;
    Ok(envelope::ok_with(&Message::general("Collaborators retrieved."), &shown))
}

/// `POST manage/{id}/collaborators/`: invites an entity; its responders
/// are told.
pub async fn invite(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let core = &st.core;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = core.pool.begin().await?;
    let (ev, _) = managed_as(core, &mut tx, &user, (&id, true, true), Permission::EventManageAny, DENIED).await?;
    let kind = match body.get("entity_type") {
        Some(Value::String(k)) if COLLAB_TYPES.contains(&k.as_str()) => k.clone(),
        _ => return Err(ApiError::bad(format!("Invalid entity_type. Must be one of: {}", COLLAB_TYPES.join(", ")))),
    };
    let Some(wanted) = body.get("entity_id").filter(|v| platform::py::truthy(v)).map(platform::py::to_str) else {
        return Err(ApiError::bad("entity_id is required."));
    };
    let role_label = text_or_blank(&body, "role_label");
    fits("role_label", role_label.as_deref(), 100)?;
    let (entity_id, name) = existing(&mut tx, &ev, &kind, &wanted).await?;
    let (conn_id, now) = (uuid::Uuid::new_v4().to_string(), platform::time::now_micros());
    let inserted = sqlx::query(
        "INSERT INTO events_connection (id, event_id, entity_type, entity_id, invite_status, role_label, created_by,
                                        updated_by, created_at, updated_at)
         VALUES (?, ?, ?, ?, 'pending', ?, ?, ?, ?, ?)",
    )
    .bind(&conn_id)
    .bind(&ev.id)
    .bind(&kind)
    .bind(&entity_id)
    .bind(&role_label)
    .bind(user.id())
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await;
    connections::inserted(inserted, "This entity has already been invited.")?;
    let details = json!({
        "entity_type": kind, "entity_id": entity_id, "name": name,
        "role_label": role_label.as_deref().filter(|l| !l.is_empty()),
    });
    history::write(&mut tx, &ev.id, user.id(), action::COLLAB_INVITED, None, Some(details)).await?;
    let new = json!({ "event_id": ev.id, "entity_type": kind, "entity_id": entity_id, "invite_status": "pending" });
    audit_change(&mut tx, user.id(), &ev, &conn_id, None, Some(new)).await?;
    let leads = leads(&mut tx, &ev, &kind, &entity_id).await?;
    let mut out = Outbox::new(core);
    let audience = Audience::Users(leads.iter().map(String::as_str).collect());
    let d = Dispatch::new(Kind::EventCollabInvited, audience, json!({ "event_title": ev.title, "entity_name": name }));
    out.dispatch(&mut tx, &d.about(&ev.id).occurrence(&conn_id).by(user.id())).await?;
    out.commit(tx).await?;
    let row = CollabRow {
        id: conn_id,
        entity_type: Some(kind),
        entity_id,
        role_label,
        invite_status: Some("pending".into()),
        rejection_reason: None,
        responded_at: None,
        created_at: now,
    };
    Ok(envelope::ok_with(&Message::general("Collaborator invited."), &show_one(core, row).await?))
}

/// `DELETE manage/{id}/collaborators/{cid}/`: removes a collaborator; its
/// responders are told.
pub async fn remove(
    State(st): State<EventsState>,
    user: AuthUser,
    Path((id, cid)): Path<(String, String)>,
) -> ApiResult<Response> {
    let core = &st.core;
    let mut tx = core.pool.begin().await?;
    let (ev, _) = managed_as(core, &mut tx, &user, (&id, true, true), Permission::EventManageAny, DENIED).await?;
    let inv = load_invite(&mut tx, &ev.id, &cid).await?.ok_or_else(|| ApiError::bad("Collaborator not found."))?;
    let kind = inv.row.entity_type.clone().unwrap_or_default();
    let name = entity_name(&mut tx, &kind, &inv.row.entity_id).await?;
    let leads = leads(&mut tx, &ev, &kind, &inv.row.entity_id).await?;
    sqlx::query("DELETE FROM events_connection WHERE id = ?").bind(&inv.row.id).execute(&mut *tx).await?;
    let details = json!({ "entity_type": kind, "entity_id": inv.row.entity_id, "name": name });
    history::write(&mut tx, &ev.id, user.id(), action::COLLAB_REMOVED, None, Some(details)).await?;
    let old = json!({ "event_id": ev.id, "entity_type": kind, "entity_id": inv.row.entity_id, "invite_status": inv.row.invite_status });
    audit_change(&mut tx, user.id(), &ev, &inv.row.id, Some(old), None).await?;
    let mut out = Outbox::new(core);
    let audience = Audience::Users(leads.iter().map(String::as_str).collect());
    let d = Dispatch::new(Kind::EventCollabRemoved, audience, json!({ "event_title": ev.title, "entity_name": name }));
    out.dispatch(&mut tx, &d.about(&ev.id).occurrence(&inv.row.id).by(user.id())).await?;
    out.commit(tx).await?;
    Ok(envelope::ok_message("Collaborator removed."))
}
