//! Event task writes: `POST manage/{id}/tasks/`, `PATCH` and `DELETE
//! manage/{id}/tasks/{task_id}/` (`task_views.py`).
//!
//! - A new task is inactive and pending admin approval, with Django's fixed
//!   values (`usage_count` 1, no variable karma).
//! - An edit of an approved task that changes its karma, type or group
//!   sends it back to review: pending, inactive, the review cleared.
//! - A delete is a soft delete, refused while karma logs name the task
//!   (ADR 0023).
//! - Each write has its `system_action_log` row, as the other task writes.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, Errors};
use platform::in_use::{self, Use};
use platform::permission::Permission;
use platform::time::now_micros;
use sqlx::MySqlConnection;

use super::form::{self, Editing, moves_reviewed};
use super::{NOT_FOUND, managed, one, show_one};
use crate::TasksState;
use crate::changes::{self, Changes, Val};
use crate::row::{Scope, TaskRow, load};
use crate::rules;
use crate::snapshot::{self, Log, Source};

/// What still names a task.
const USES: [Use; 1] = [Use { label: "karma logs", table: "karma_activity_log", column: "task_id" }];

/// The columns that send a task (back) to review.
fn to_review() -> Changes {
    let mut c = Changes::default();
    c.put("approval_status", Val::Text(Some("pending".into())));
    c.put("active", Val::Bool(false));
    c.put("rejection_reason", Val::Text(None));
    c.put("reviewed_by_admin_id", Val::Text(None));
    c.put("reviewed_at", Val::Time(None));
    c
}

/// The task `task_id` of event `event_id`, live and locked.
async fn locked(conn: &mut MySqlConnection, event_id: &str, task_id: &str) -> ApiResult<TaskRow> {
    load(conn, task_id, Scope::Live, true)
        .await?
        .filter(|t| t.event_id.as_deref() == Some(event_id))
        .ok_or_else(|| ApiError::bad(NOT_FOUND))
}

/// Loads `id` after a write.
async fn reload(conn: &mut MySqlConnection, id: &str) -> ApiResult<TaskRow> {
    load(conn, id, Scope::Any, false).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("task {id} vanished")))
}

/// `POST manage/{id}/tasks/`.
pub async fn create(
    State(st): State<TasksState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let core = &st.core;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = core.pool.begin().await?;
    let ev = managed(core, &mut tx, &user, (&id, true), Permission::EventManageAny).await?;
    let checked = form::validate(&mut tx, &body, None).await?.map_err(Errors::into_message_error)?;
    let mut columns = Changes::defaults();
    columns.apply(checked);
    columns.apply(to_review());
    columns.put("variable_karma", Val::Bool(false));
    columns.put("usage_count", Val::Int(Some(1)));
    columns.put("event_id", Val::Text(Some(ev.id.clone())));
    let task_id = uuid::Uuid::new_v4().to_string();
    changes::insert(&mut tx, &task_id, &columns, user.id(), now_micros()).await.map_err(rules::clash)?;
    let task = reload(&mut tx, &task_id).await?;
    let new = snapshot::of(&mut tx, &task, Some(Source::Platform)).await?;
    let log = Log {
        action: Action::TaskCreate,
        task: &task,
        actor: user.id(),
        subject: Some(user.id()),
        old: None,
        new: Some(new),
        remarks: "Task created for an event",
    };
    snapshot::record(&mut tx, log).await?;
    let row = one(&mut tx, &ev.id, &task_id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    tx.commit().await?;
    let text = "Task created and linked to event. Pending admin approval.";
    Ok(envelope::ok_with(&Message::general(text), &show_one(core, row).await?))
}

/// `PATCH manage/{id}/tasks/{task_id}/`: a partial edit.
pub async fn patch(
    State(st): State<TasksState>,
    user: AuthUser,
    Path((id, task_id)): Path<(String, String)>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let core = &st.core;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = core.pool.begin().await?;
    let ev = managed(core, &mut tx, &user, (&id, false), Permission::EventManageAny).await?;
    let task = locked(&mut tx, &ev.id, &task_id).await?;
    let editing = Editing { id: &task.id, hashtag: &task.hashtag };
    let mut columns = form::validate(&mut tx, &body, Some(editing)).await?.map_err(Errors::into_message_error)?;
    let reviewed = task.approval_status == "approved"
        && moves_reviewed(&columns, (task.karma, &task.type_id, task.ig_id.as_deref()));
    if reviewed {
        columns.apply(to_review());
    }
    let old = snapshot::of(&mut tx, &task, None).await?;
    changes::update(&mut tx, &task.id, &columns, user.id(), now_micros()).await.map_err(rules::clash)?;
    let saved = reload(&mut tx, &task.id).await?;
    let new = snapshot::of(&mut tx, &saved, None).await?;
    let remarks = if reviewed { "Event task changed and sent back for review" } else { "Event task updated" };
    let log = Log {
        action: Action::TaskUpdate,
        task: &saved,
        actor: user.id(),
        subject: Some(user.id()),
        old: Some(old),
        new: Some(new),
        remarks,
    };
    snapshot::record(&mut tx, log).await?;
    let row = one(&mut tx, &ev.id, &task.id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    tx.commit().await?;
    Ok(envelope::ok_with(&Message::general("Task updated successfully."), &show_one(core, row).await?))
}

/// `DELETE manage/{id}/tasks/{task_id}/`: a soft delete.
pub async fn remove(
    State(st): State<TasksState>,
    user: AuthUser,
    Path((id, task_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let core = &st.core;
    let mut tx = core.pool.begin().await?;
    let ev = managed(core, &mut tx, &user, (&id, false), Permission::EventManageAny).await?;
    let task = locked(&mut tx, &ev.id, &task_id).await?;
    if rules::is_protected(&task.hashtag) {
        return Err(ApiError::bad(rules::SYSTEM_DELETE));
    }
    if let Some(text) = in_use::refusal("task", &in_use::count(&mut tx, &USES, &task.id).await?) {
        return Err(ApiError::bad(text));
    }
    let old = snapshot::of(&mut tx, &task, None).await?;
    changes::soft_delete(&mut tx, &task.id, user.id(), now_micros()).await?;
    let saved = reload(&mut tx, &task.id).await?;
    let new = snapshot::of(&mut tx, &saved, None).await?;
    let log = Log {
        action: Action::TaskDelete,
        task: &saved,
        actor: user.id(),
        subject: Some(user.id()),
        old: Some(old),
        new: Some(new),
        remarks: "Event task soft-deleted",
    };
    snapshot::record(&mut tx, log).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Task deleted successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_resets_status_activity_and_review() {
        let c = to_review();
        assert_eq!(c.get("approval_status"), Some(&Val::Text(Some("pending".into()))));
        assert_eq!(c.get("active"), Some(&Val::Bool(false)));
        assert_eq!(c.get("reviewed_by_admin_id"), Some(&Val::Text(None)));
        assert_eq!(c.get("reviewed_at"), Some(&Val::Time(None)));
        assert_eq!(c.get("rejection_reason"), Some(&Val::Text(None)));
    }
}
