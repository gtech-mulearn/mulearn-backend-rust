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
use notify::write::{Note, Outbox};
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, Errors};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::time::now_micros;
use serde_json::{Map, json};
use sqlx::MySqlConnection;

use super::form::{Changes, Val, bind, validate};
use super::one::{Form, NOT_FOUND};
use crate::TasksState;
use crate::row::{Scope, TaskRow, load};
use crate::rules::{self, HASHTAG_TAKEN};
use crate::skills;
use crate::snapshot::{self, Log, Source};

/// The refusal for an event the caller cannot link.
const EVENT_REFUSED: &str = "Selected event does not exist or is not accessible.";
/// Django's refusal to activate an unapproved IG-lead task.
pub const IG_LEAD_INACTIVE: &str = "Pending or unapproved IG Lead tasks cannot be activated outside verification.";
/// The same refusal for any other unapproved task (W2-TSK-5).
pub const UNAPPROVED_INACTIVE: &str = "Pending or unapproved tasks cannot be activated outside verification.";

/// The columns a create writes and their model defaults.
fn defaults() -> Vec<(&'static str, Val)> {
    let null = || Val::Text(None);
    vec![
        ("hashtag", null()),
        ("discord_link", null()),
        ("title", null()),
        ("description", null()),
        ("karma", Val::Int(None)),
        ("channel_id", null()),
        ("type_id", null()),
        ("active", Val::Bool(true)),
        ("variable_karma", Val::Bool(false)),
        ("usage_count", Val::Int(Some(1))),
        ("level_id", null()),
        ("org_id", null()),
        ("ig_id", null()),
        ("event", null()),
        ("bonus_karma", Val::Int(None)),
        ("bonus_time", Val::Time(None)),
        ("event_id", null()),
    ]
}

/// One field error as `message = {field: [text]}`.
fn field_error(field: &str, text: &str) -> ApiError {
    let mut errors = Errors::default();
    errors.add(field, text);
    errors.into_message_error()
}

/// A write error, with a race on the hashtag's unique key as its 400.
fn clash(err: sqlx::Error) -> ApiError {
    if rules::is_hashtag_clash(&err) { field_error("hashtag", HASHTAG_TAKEN) } else { err.into() }
}

/// Django's `_is_event_accessible`: a live event the caller may see.
async fn event_visible(st: &TasksState, user: &AuthUser, id: &str) -> sqlx::Result<bool> {
    let viewer = Viewer::user(&st.core.pool, user.id()).await?;
    let mut w = Where::default();
    w.and("e.id = ?", [Arg::Str(id.to_owned())]);
    w.and("e.deleted_at IS NULL AND e.status IN ('published', 'ongoing')", []);
    condition(&viewer, &mut w);
    let sql = format!("SELECT EXISTS (SELECT 1 FROM events e WHERE {})", w.sql());
    platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), w.args()).fetch_one(&st.core.pool).await
}

/// Refuses an `event_id` the caller cannot link.
async fn check_event(st: &TasksState, user: &AuthUser, changes: &Changes) -> ApiResult<()> {
    if let Some(Some(id)) = changes.event_id()
        && !id.is_empty()
        && !event_visible(st, user, id).await?
    {
        return Err(field_error("event_id", EVENT_REFUSED));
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
    let mut tx = st.core.pool.begin().await?;
    let changes = validated(&mut tx, &body, None).await?;
    check_event(&st, &user, &changes).await?;
    let mut columns = defaults();
    for (column, value) in changes.set {
        if let Some(slot) = columns.iter_mut().find(|(c, _)| *c == column) {
            slot.1 = value;
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let names: Vec<&str> = columns.iter().map(|(c, _)| *c).collect();
    let sql = format!(
        "INSERT INTO task_list (id, {}, approval_status, is_deleted, created_by, updated_by, created_at, updated_at)
         VALUES (?, {}, 'approved', 0, ?, ?, ?, ?)",
        names.join(", "),
        platform::sql::marks(names.len())
    );
    let now = now_micros();
    let mut insert = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&id);
    for (_, value) in &columns {
        insert = bind(insert, value);
    }
    insert.bind(user.id()).bind(user.id()).bind(now).bind(now).execute(&mut *tx).await.map_err(clash)?;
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
    let mut tx = st.core.pool.begin().await?;
    let task = load(&mut tx, &id, Scope::Live, true).await?.ok_or_else(|| ApiError::NotFoundText(NOT_FOUND.into()))?;
    let changes = validated(&mut tx, &body, Some(&task)).await?;
    check_event(&st, &user, &changes).await?;
    if changes.get("active") == Some(&Val::Bool(true)) && task.approval_status != "approved" {
        let text = if task.is_ig_lead_task(&mut tx).await? { IG_LEAD_INACTIVE } else { UNAPPROVED_INACTIVE };
        return Err(ApiError::bad(text));
    }
    let old = snapshot::of(&mut tx, &task, None).await?;
    let sets: String = changes.set.iter().map(|(c, _)| format!("{c} = ?, ")).collect::<Vec<_>>().concat();
    let sql = format!("UPDATE task_list SET {sets}updated_by = ?, updated_at = ? WHERE id = ?");
    let mut update = sqlx::query(sqlx::AssertSqlSafe(sql));
    for (_, value) in &changes.set {
        update = bind(update, value);
    }
    update.bind(user.id()).bind(now_micros()).bind(&task.id).execute(&mut *tx).await.map_err(clash)?;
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
    let now = now_micros();
    sqlx::query(
        "UPDATE task_list SET is_deleted = 1, active = 0, deleted_at = ?, deleted_by = ?, updated_by = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(now)
    .bind(user.id())
    .bind(user.id())
    .bind(now)
    .bind(&task.id)
    .execute(&mut *tx)
    .await?;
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
    if let Some(requester) = saved.requested_by.as_deref().filter(|r| *r != user.id()) {
        let name: Option<String> = sqlx::query_scalar("SELECT full_name FROM user WHERE id = ?")
            .bind(user.id())
            .fetch_optional(&mut *tx)
            .await?;
        let description = format!("Your task \"{}\" was deleted by {}.", saved.title, name.unwrap_or_default());
        let note = Note {
            title: "Task Deleted",
            description: &description,
            button: Some("View"),
            url: ig_lead.then_some("/dashboard/ig/tasks/"),
            created_by: user.id(),
        };
        outbox.personal(&mut tx, &[requester], &note).await?;
    }
    outbox.commit(tx, &st.core.django_cache).await?;
    Ok(envelope::ok_message("Task deleted successfully"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn a_create_writes_every_model_column_once() {
        let names: Vec<&str> = defaults().iter().map(|(c, _)| *c).collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len());
        assert_eq!(defaults().iter().find(|(c, _)| *c == "active").map(|(_, v)| v), Some(&Val::Bool(true)));
        assert_eq!(defaults().iter().find(|(c, _)| *c == "usage_count").map(|(_, v)| v), Some(&Val::Int(Some(1))));
        assert_eq!(defaults().iter().find(|(c, _)| *c == "bonus_karma").map(|(_, v)| v), Some(&Val::Int(None)));
    }

    #[test]
    fn errors_name_the_field() {
        let err = field_error("event_id", EVENT_REFUSED);
        let ApiError::BadRequest { message, .. } = err else { panic!("400 expected") };
        assert_eq!(message.extra.get("event_id"), Some(&Value::from(vec![EVENT_REFUSED])));
        assert_eq!(message.general, Vec::<Value>::new());
    }
}
