//! IG-lead writes: `POST dashboard/ig/tasks/`, `PUT`/`PATCH`/`DELETE
//! dashboard/ig/tasks/{id}/`.
//!
//! - A submission is inactive and pending, with Django's fixed values
//!   (`usage_count` 1, no variable or bonus karma).
//! - An edit sends the task back to pending and clears the review; an
//!   approved task cannot be edited or deleted.
//! - Each write has its history row (`submission_source` `ig_lead` on
//!   creates and edits). Creates and edits tell the cluster's reviewers
//!   (W2-TSK-10).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use notify::write::Outbox;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, Errors};
use platform::time::{now_micros, py_isoformat_utc, whole_second};
use serde_json::json;
use sqlx::MySqlConnection;

use super::form::{self, Checked, IG_INACTIVE, Payload};
use super::{authorized, denied, ig_code, view};
use crate::TasksState;
use crate::access::TaskRoles;
use crate::changes::{self, Changes, Val};
use crate::fields;
use crate::notice;
use crate::row::{Scope, TaskRow, load};
use crate::rules;
use crate::skills;
use crate::snapshot::{self, Log, Source};

const NOT_LEAD: &str = "You are not authorized as an IG Lead for this Interest Group.";

/// The caller's name.
async fn name_of(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT full_name FROM user WHERE id = ?").bind(id).fetch_optional(conn).await
}

/// The body, refusing locked fields and an interest group the caller does
/// not lead (`refusal` is the 403).
async fn payload(
    conn: &mut MySqlConnection,
    roles: &TaskRoles,
    body: &Body,
    refusal: impl Fn() -> ApiError,
) -> ApiResult<Payload> {
    let payload = form::normalize(body)?;
    if let Some(err) = form::locked(&payload) {
        return Err(err);
    }
    if let Some(id) = form::target_ig(&payload)
        && let Some(code) = ig_code(conn, id).await?
        && !roles.leads(Some(&code))
    {
        return Err(refusal());
    }
    Ok(payload)
}

/// The columns a submission or resubmission sets besides the form's.
fn pending(by: &str, now: NaiveDateTime) -> Changes {
    let mut c = Changes::default();
    c.put("active", Val::Bool(false));
    c.put("approval_status", Val::Text(Some("pending".into())));
    c.put("rejection_reason", Val::Text(None));
    c.put("reviewed_by_admin_id", Val::Text(None));
    c.put("reviewed_at", Val::Time(None));
    c.put("requested_by", Val::Text(Some(by.into())));
    c.put("requested_at", Val::Time(Some(whole_second(now))));
    c
}

/// Loads `id` after a write.
async fn reload(conn: &mut MySqlConnection, id: &str) -> ApiResult<TaskRow> {
    load(conn, id, Scope::Any, false).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("task {id} vanished")))
}

/// Records the write and tells the reviewers, in the same transaction.
async fn submitted(
    conn: &mut MySqlConnection,
    outbox: &mut Outbox,
    (task, actor, name): (&TaskRow, &str, &str),
    (action, old, remarks): (Action, Option<serde_json::Value>, &str),
    resubmitted: bool,
) -> ApiResult<()> {
    let new = snapshot::of(conn, task, Some(Source::IgLead)).await?;
    let log = Log { action, task, actor, subject: Some(actor), old, new: Some(new), remarks };
    snapshot::record(conn, log).await?;
    notice::reviewers(conn, outbox, task, actor, name, resubmitted).await?;
    Ok(())
}

/// `POST dashboard/ig/tasks/`.
pub async fn create(
    State(st): State<TasksState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let roles = TaskRoles::load(&st.core.permissions, user.id()).await?;
    if roles.lead_codes().is_empty() {
        return Err(ApiError::Forbidden(NOT_LEAD.into()));
    }
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let payload = payload(&mut tx, &roles, &body, || ApiError::Forbidden(NOT_LEAD.into())).await?;
    let checked: Checked = form::validate(&mut tx, &payload, None, false).await?.map_err(Errors::into_message_error)?;
    if !roles.leads(checked.ig_code.as_deref()) {
        return Err(ApiError::Forbidden(NOT_LEAD.into()));
    }
    let now = now_micros();
    let mut columns = Changes::defaults();
    columns.apply(checked.changes);
    columns.apply(pending(user.id(), now));
    columns.put("bonus_karma", Val::Int(Some(0)));
    let id = uuid::Uuid::new_v4().to_string();
    changes::insert(&mut tx, &id, &columns, user.id(), now).await.map_err(rules::clash)?;
    if let Some(ids) = checked.skill_ids.filter(|ids| !ids.is_empty()) {
        skills::replace(&mut tx, &id, &ids, user.id()).await?;
    }
    let task = reload(&mut tx, &id).await?;
    let name = name_of(&mut tx, user.id()).await?.unwrap_or_default();
    let mut outbox = Outbox::new();
    let log = (Action::TaskCreate, None, "Task submitted for verification");
    submitted(&mut tx, &mut outbox, (&task, user.id(), &name), log, false).await?;
    outbox.commit(tx, &st.core.django_cache).await?;
    Ok(envelope::ok_with(
        &Message::general("Task submitted for verification."),
        &json!({
            "id": task.id,
            "hashtag": task.hashtag,
            "title": task.title,
            "approval_status": task.approval_status,
            "active": task.active,
            "ig_id": task.ig_id,
            "requested_by": name,
            "requested_at": task.requested_at.map(py_isoformat_utc),
            "created_by": name,
            "created_at": py_isoformat_utc(task.created_at),
            "updated_by": name,
            "updated_at": py_isoformat_utc(task.updated_at),
        }),
    ))
}

/// `PUT` (`partial` false) or `PATCH` of `dashboard/ig/tasks/{id}/`.
async fn update(st: TasksState, user: AuthUser, id: String, body: Body, partial: bool) -> ApiResult<Response> {
    let roles = TaskRoles::load(&st.core.permissions, user.id()).await?;
    if roles.lead_codes().is_empty() {
        return Err(denied("edit"));
    }
    let mut tx = st.core.pool.begin().await?;
    let payload = payload(&mut tx, &roles, &body, || denied("edit")).await?;
    let task = authorized(&mut tx, &roles, &id, "edit", true).await?;
    if task.approval_status == "approved" {
        return Err(ApiError::bad("Cannot edit an approved task."));
    }
    let checked = form::validate(&mut tx, &payload, Some(&task), partial).await?.map_err(Errors::into_message_error)?;
    if checked.ig_code.is_some() && !roles.leads(checked.ig_code.as_deref()) {
        return Err(denied("edit"));
    }
    if checked.ig_code.is_none() && task.ig_status.as_deref() != Some("active") {
        return Err(fields::error("ig", IG_INACTIVE));
    }
    let old = snapshot::of(&mut tx, &task, None).await?;
    let resubmitted = matches!(task.approval_status.as_str(), "rejected" | "changes_requested");
    let now = now_micros();
    let mut columns = checked.changes;
    columns.apply(pending(user.id(), now));
    changes::update(&mut tx, &task.id, &columns, user.id(), now).await.map_err(rules::clash)?;
    if let Some(ids) = &checked.skill_ids {
        skills::replace(&mut tx, &task.id, ids, user.id()).await?;
    }
    let saved = reload(&mut tx, &task.id).await?;
    let name = name_of(&mut tx, user.id()).await?.unwrap_or_default();
    let (action, remarks) = if resubmitted {
        (Action::TaskResubmit, "Task resubmitted for verification")
    } else {
        (Action::TaskUpdate, "Task updated and submitted for verification")
    };
    let mut outbox = Outbox::new();
    submitted(&mut tx, &mut outbox, (&saved, user.id(), &name), (action, Some(old), remarks), resubmitted).await?;
    let item = view::one(&mut tx, &saved.id).await?;
    outbox.commit(tx, &st.core.django_cache).await?;
    Ok(envelope::ok_with(&Message::general("Task updated and resubmitted for verification."), &item))
}

/// `PUT dashboard/ig/tasks/{id}/`.
pub async fn put(
    State(st): State<TasksState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    update(st, user, id, Body::parse(&headers, &bytes)?, false).await
}

/// `PATCH dashboard/ig/tasks/{id}/`.
pub async fn patch(
    State(st): State<TasksState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    update(st, user, id, Body::parse(&headers, &bytes)?, true).await
}

/// `DELETE dashboard/ig/tasks/{id}/`: a soft delete of an unapproved task.
pub async fn remove(State(st): State<TasksState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let roles = TaskRoles::load(&st.core.permissions, user.id()).await?;
    let mut tx = st.core.pool.begin().await?;
    let task = authorized(&mut tx, &roles, &id, "delete", true).await?;
    if task.approval_status == "approved" {
        return Err(ApiError::bad("Cannot delete an approved task."));
    }
    let old = snapshot::of(&mut tx, &task, None).await?;
    let now = now_micros();
    changes::soft_delete(&mut tx, &task.id, user.id(), now).await?;
    let saved = reload(&mut tx, &task.id).await?;
    let new = snapshot::of(&mut tx, &saved, None).await?;
    let subject = saved.requested_by.as_deref().unwrap_or(user.id());
    let log = Log {
        action: Action::TaskDelete,
        task: &saved,
        actor: user.id(),
        subject: Some(subject),
        old: Some(old),
        new: Some(new),
        remarks: "Task soft-deleted by IG Lead",
    };
    snapshot::record(&mut tx, log).await?;
    let name = name_of(&mut tx, user.id()).await?;
    tx.commit().await?;
    Ok(envelope::ok_with(
        &Message::general("Task deleted successfully."),
        &json!({"task_id": saved.id, "deleted_by": name, "deleted_at": py_isoformat_utc(whole_second(now))}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_submission_is_pending_inactive_and_unreviewed() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 8, 14).unwrap_or_default();
        let now = day.and_hms_micro_opt(0, 0, 0, 700_000).unwrap_or_default();
        let c = pending("u1", now);
        assert_eq!(c.get("active"), Some(&Val::Bool(false)));
        assert_eq!(c.get("approval_status"), Some(&Val::Text(Some("pending".into()))));
        assert_eq!(c.get("reviewed_by_admin_id"), Some(&Val::Text(None)));
        assert_eq!(c.get("rejection_reason"), Some(&Val::Text(None)));
        assert_eq!(c.get("requested_by"), Some(&Val::Text(Some("u1".into()))));
        assert_eq!(c.get("requested_at"), Some(&Val::Time(day.and_hms_opt(0, 0, 0))), "Django's whole second");
    }
}
