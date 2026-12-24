//! `POST dashboard/task/`, `PUT` and `DELETE dashboard/task/{id}/`: staff
//! writes, each in one transaction with its history row.
//!
//! - A create writes every column Django's model writes, with its defaults
//!   (`approval_status` approved, live at once unless `active` says not).
//! - An edit may set `active` only on an approved task (W2-TSK-5: Django
//!   refused it for IG-lead tasks only, so a pending company or mentor task
//!   could go live without review). Skill links are written for the row's
//!   id (W2-TSK-25).
//! - A delete is soft. System tasks are kept (W2-TSK-6). The requester, when
//!   someone else, gets a notification in the same transaction.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use events::visibility::{Viewer, condition};
use notify::write::Outbox;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, Errors};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::time::now_micros;
use serde_json::{Map, json};
use sqlx::MySqlConnection;

use super::form::validate;
use super::one::{Form, NOT_FOUND};
use crate::TasksState;
use crate::changes::{self, Changes, Val};
use crate::fields;
use crate::notice::{self, Notice};
use crate::row::{Scope, TaskRow, load};
use crate::rules;
use crate::skills;
use crate::snapshot::{self, Log, Source};

/// The refusal for an event the caller cannot link.
const EVENT_REFUSED: &str = "Selected event does not exist or is not accessible.";
/// Django's refusal to activate an unapproved IG-lead task.
pub const IG_LEAD_INACTIVE: &str = "Pending or unapproved IG Lead tasks cannot be activated outside verification.";
/// The same refusal for any other unapproved task (W2-TSK-5).
pub const UNAPPROVED_INACTIVE: &str = "Pending or unapproved tasks cannot be activated outside verification.";

/// Django's `_is_event_accessible`: a live event the caller may see, read
/// on the write's own connection (a second one from the pool, taken while
/// the transaction held the first, could wait on a pool every request held
/// that way).
async fn event_visible(conn: &mut MySqlConnection, user: &AuthUser, id: &str) -> sqlx::Result<bool> {
    let viewer = Viewer::user(&mut *conn, user.id()).await?;
    let mut w = Where::default();
    w.and("e.id = ?", [Arg::Str(id.to_owned())]);
    w.and("e.deleted_at IS NULL AND e.status IN ('published', 'ongoing')", []);
    condition(&viewer, &mut w);
    let sql = format!("SELECT EXISTS (SELECT 1 FROM events e WHERE {})", w.sql());
    platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), w.args()).fetch_one(conn).await
}

/// Refuses an `event_id` the caller cannot link.
async fn check_event(conn: &mut MySqlConnection, user: &AuthUser, changes: &Changes) -> ApiResult<()> {
    if let Some(Some(id)) = changes.event_id()
        && !id.is_empty()
        && !event_visible(conn, user, id).await?
    {
        return Err(fields::error("event_id", EVENT_REFUSED));
    }
    Ok(())
}

/// The body's field errors as `message = serializer.errors`.
async fn validated(conn: &mut MySqlConnection, body: &Body, editing: Option<&TaskRow>) -> ApiResult<Changes> {
    validate(conn, body, editing).await?.map_err(Errors::into_message_error)
}

/// The task after a write, as stored.
async fn reload(conn: &mut MySqlConnection, id: &str) -> ApiResult<TaskRow> {
    load(conn, id, Scope::Any, false).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("task {id} vanished")))
}

/// `POST dashboard/task/`.
pub async fn create(
    State(st): State<TasksState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let skill_ids = skills::staff_ids(&body).unwrap_or_default();
    if let Some(message) = skills::too_many(&skill_ids) {
        return Err(fields::error("skill_ids", &message));
    }
    let mut tx = st.core.pool.begin().await?;
    let changes = validated(&mut tx, &body, None).await?;
    check_event(&mut tx, &user, &changes).await?;
    let mut columns = Changes::defaults();
    columns.apply(changes);
    let id = uuid::Uuid::new_v4().to_string();
    changes::insert(&mut tx, &id, &columns, user.id(), now_micros()).await.map_err(rules::clash)?;
    if !skill_ids.is_empty() {
        skills::replace(&mut tx, &id, &skill_ids, user.id()).await?;
    }
    let task = reload(&mut tx, &id).await?;
    let new = snapshot::of(&mut tx, &task, Some(Source::Platform)).await?;
    let log = Log {
        action: Action::TaskCreate,
        task: &task,
        actor: user.id(),
        subject: Some(user.id()),
        old: None,
        new: Some(new),
        remarks: "Task created by platform staff",
    };
    snapshot::record(&mut tx, log).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Task Created Successfully"))
}

/// `PUT dashboard/task/{id}/`: a partial edit.
pub async fn edit(
    State(st): State<TasksState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let skill_ids = skills::staff_ids(&body);
    if let Some(message) = skill_ids.as_deref().and_then(skills::too_many) {
        return Err(fields::error("skill_ids", &message));
    }
    let mut tx = st.core.pool.begin().await?;
    let task = load(&mut tx, &id, Scope::Live, true).await?.ok_or_else(|| ApiError::NotFoundText(NOT_FOUND.into()))?;
    let changes = validated(&mut tx, &body, Some(&task)).await?;
    check_event(&mut tx, &user, &changes).await?;
    if changes.get("active") == Some(&Val::Bool(true)) && task.approval_status != "approved" {
        let text = if task.is_ig_lead_task(&mut tx).await? { IG_LEAD_INACTIVE } else { UNAPPROVED_INACTIVE };
        return Err(ApiError::bad(text));
    }
    let old = snapshot::of(&mut tx, &task, None).await?;
    changes::update(&mut tx, &task.id, &changes, user.id(), now_micros()).await.map_err(rules::clash)?;
    if let Some(ids) = &skill_ids {
        skills::replace(&mut tx, &task.id, ids, user.id()).await?;
    }
    let saved = reload(&mut tx, &task.id).await?;
    let new = snapshot::of(&mut tx, &saved, None).await?;
    let log = Log {
        action: Action::TaskUpdate,
        task: &saved,
        actor: user.id(),
        subject: Some(saved.requested_by.as_deref().unwrap_or(user.id())),
        old: Some(old),
        new: Some(new),
        remarks: "Task updated via Dashboard Task API",
    };
    snapshot::record(&mut tx, log).await?;
    tx.commit().await?;
    let form = serde_json::to_value(Form::from(&saved)).map_err(ApiError::internal)?;
    Ok(envelope::ok_with(&Message { general: vec![form], extra: Map::new() }, &json!({})))
}

/// `DELETE dashboard/task/{id}/`: a soft delete.
pub async fn remove(State(st): State<TasksState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskManage).await?;
    let mut tx = st.core.pool.begin().await?;
    let task = load(&mut tx, &id, Scope::Live, true).await?.ok_or_else(|| ApiError::NotFoundText(NOT_FOUND.into()))?;
    if rules::is_protected(&task.hashtag) {
        return Err(ApiError::bad(rules::SYSTEM_DELETE));
    }
    let ig_lead = task.is_ig_lead_task(&mut tx).await?;
    let old = snapshot::of(&mut tx, &task, None).await?;
    changes::soft_delete(&mut tx, &task.id, user.id(), now_micros()).await?;
    let saved = reload(&mut tx, &task.id).await?;
    let new = snapshot::of(&mut tx, &saved, None).await?;
    let log = Log {
        action: Action::TaskDelete,
        task: &saved,
        actor: user.id(),
        subject: Some(saved.requested_by.as_deref().unwrap_or(user.id())),
        old: Some(old),
        new: Some(new),
        remarks: "Task soft-deleted by staff",
    };
    snapshot::record(&mut tx, log).await?;
    let mut outbox = Outbox::new();
    if notice::recipient(&saved, user.id()).is_some() {
        let name = platform::db::full_name(&mut *tx, user.id()).await?;
        let description = format!("Your task \"{}\" was deleted by {}.", saved.title, name.unwrap_or_default());
        let url = ig_lead.then_some("/dashboard/ig/tasks/");
        let note = Notice { title: "Task Deleted", description: &description, url };
        notice::submitter(&mut tx, &mut outbox, &saved, user.id(), &note).await?;
    }
    outbox.commit(tx, &st.core.django_cache).await?;
    Ok(envelope::ok_message("Task deleted successfully"))
}
