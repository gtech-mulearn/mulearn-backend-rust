//! Company task writes: `POST tasks/`, `PUT`, `PATCH` and `DELETE
//! tasks/{task_id}/` (Django `CompanyTaskListCreateAPI.post`,
//! `CompanyTaskDetailAPI.put`, `.patch`, `.delete`).
//!
//! A create counts the caller's open tasks under the company row lock: the
//! company's waiting and returned tasks for the owner or a co-admin, the
//! mentor's own drafts for a mentor (W4-COM-13, W4-COM-24). An edit by the
//! owner or a co-admin puts the task back to waiting, inactive, with the
//! review cleared; submitting a draft counts against the same cap. A
//! delete is soft and also makes the task inactive (W4-COM-34: Django left
//! an approved task live after deleting it).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, Errors};
use platform::time::{now_micros, whole_second};
use serde_json::json;
use sqlx::MySqlConnection;
use tasks::changes::{self, Changes, Val};
use tasks::rules;

use super::{NOT_FOUND, form, one};
use crate::CompaniesState;
use crate::actor::{self, Actor, wanted};

/// A create refused to a caller with no company.
pub const NO_SUBMIT: &str = "You must have a verified company profile to submit tasks.";
/// An edit refused.
pub const EDIT: &str = "You must be the company owner or an accepted co-admin to edit tasks.";
/// A delete refused.
pub const DELETE: &str = "You must be the company owner or an accepted co-admin to delete tasks.";
/// The most open tasks: a company's waiting or returned ones, or a mentor's
/// drafts.
pub const CAP: i64 = 5;
/// The draft status of a mentor's task.
pub const DRAFT: &str = "draft";

/// The 429 when `draft` (a mentor's drafts) or the company's waiting tasks
/// reached [`CAP`].
///
/// ```
/// use companies::company_tasks::write::cap_refusal;
/// assert_eq!(
///     cap_refusal(false),
///     "You already have 5 pending/changes-requested tasks. Resolve those before submitting more."
/// );
/// assert_eq!(cap_refusal(true), "You already have 5 draft tasks. Resolve those before drafting more.");
/// ```
pub fn cap_refusal(draft: bool) -> String {
    if draft {
        format!("You already have {CAP} draft tasks. Resolve those before drafting more.")
    } else {
        format!("You already have {CAP} pending/changes-requested tasks. Resolve those before submitting more.")
    }
}

/// Locks the company and refuses past the cap of `draft`s by `user` or of
/// the company's waiting tasks.
async fn within_cap(conn: &mut MySqlConnection, a: &Actor, user: &str, draft: bool) -> ApiResult<()> {
    sqlx::query("SELECT id FROM company WHERE id = ? FOR UPDATE").bind(&a.company.id).execute(&mut *conn).await?;
    let open: i64 = if draft {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM task_list WHERE submitted_by_company_id = ? AND is_deleted = 0
                AND approval_status = 'draft' AND requested_by = ?",
        )
        .bind(&a.company.id)
        .bind(user)
        .fetch_one(&mut *conn)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM task_list WHERE submitted_by_company_id = ? AND is_deleted = 0
                AND approval_status IN ('pending', 'changes_requested')",
        )
        .bind(&a.company.id)
        .fetch_one(&mut *conn)
        .await?
    };
    if open >= CAP { Err(ApiError::coded(429, cap_refusal(draft))) } else { Ok(()) }
}

/// The columns that put a task back to waiting with its review cleared.
pub fn waiting() -> Changes {
    let mut c = Changes::default();
    c.put("active", Val::Bool(false));
    c.put("approval_status", Val::Text(Some("pending".into())));
    c.put("rejection_reason", Val::Text(None));
    c.put("reviewed_by_admin_id", Val::Text(None));
    c.put("reviewed_at", Val::Time(None));
    c
}

/// `POST tasks/`.
pub async fn create(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let wanted = wanted(raw.as_deref());
    let a = actor::require(&mut tx, user.id(), wanted.as_deref(), ApiError::coded(403, NO_SUBMIT)).await?;
    let draft = !a.manages();
    within_cap(&mut tx, &a, user.id(), draft).await?;
    let checked = form::model(&mut tx, &body, None, true).await?.map_err(Errors::into_message_error)?;
    let now = now_micros();
    let mut columns = Changes::defaults();
    columns.apply(checked.changes);
    columns.put("active", Val::Bool(false));
    columns.put("approval_status", Val::Text(Some(if draft { DRAFT } else { "pending" }.into())));
    columns.put("requested_by", Val::Text(Some(user.id().into())));
    columns.put("requested_at", Val::Time(Some(whole_second(now))));
    columns.put("submitted_by_company_id", Val::Text(Some(a.company.id.clone())));
    let id = uuid::Uuid::new_v4().to_string();
    changes::insert(&mut tx, &id, &columns, user.id(), now).await.map_err(rules::clash)?;
    if let Some(ids) = checked.skill_ids.filter(|ids| !ids.is_empty()) {
        tasks::skills::replace(&mut tx, &id, &ids, user.id()).await?;
    }
    tx.commit().await?;
    Ok(ok_message(if draft { "Task saved as a draft." } else { "Task submitted for approval." }))
}

/// Task `id` of the company, locked: its status and author, or 404.
async fn locked(conn: &mut MySqlConnection, company: &str, id: &str) -> ApiResult<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT approval_status, requested_by FROM task_list
          WHERE id = ? AND submitted_by_company_id = ? AND is_deleted = 0 FOR UPDATE",
    )
    .bind(id)
    .bind(company)
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| ApiError::coded(404, NOT_FOUND))
}

/// Whether `user` may edit a task in `status` by `author` without managing:
/// their own draft only.
///
/// ```
/// use companies::company_tasks::write::own_draft;
/// assert!(own_draft("draft", Some("u1"), "u1"));
/// assert!(!own_draft("draft", Some("u2"), "u1"));
/// assert!(!own_draft("pending", Some("u1"), "u1"));
/// assert!(!own_draft("draft", None, "u1"));
/// ```
pub fn own_draft(status: &str, author: Option<&str>, user: &str) -> bool {
    status == DRAFT && author == Some(user)
}

/// `PUT` (`patch` false) or `PATCH` of task `id`.
async fn edit(
    st: CompaniesState,
    user: AuthUser,
    raw: Option<String>,
    id: String,
    body: Body,
    patch: bool,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let wanted = wanted(raw.as_deref());
    let a = actor::require(&mut tx, user.id(), wanted.as_deref(), ApiError::coded(403, EDIT)).await?;
    let (status, author) = locked(&mut tx, &a.company.id, &id).await?;
    if !a.manages() && !own_draft(&status, author.as_deref(), user.id()) {
        return Err(ApiError::coded(403, EDIT));
    }
    if a.manages() && status == DRAFT {
        within_cap(&mut tx, &a, user.id(), false).await?;
    }
    let checked = if patch {
        form::patch(&mut tx, &body, &id).await?.map_err(form::invalid)?
    } else {
        form::model(&mut tx, &body, Some(&id), false).await?.map_err(Errors::into_message_error)?
    };
    let mut columns = checked.changes;
    if a.manages() {
        columns.apply(waiting());
    }
    let now = now_micros();
    changes::update(&mut tx, &id, &columns, user.id(), now).await.map_err(rules::clash)?;
    if let Some(ids) = &checked.skill_ids {
        tasks::skills::replace(&mut tx, &id, ids, user.id()).await?;
    }
    let text = match (a.manages(), patch) {
        (false, _) => "Draft task updated successfully.",
        (true, true) => "Task updated successfully and submitted for admin review.",
        (true, false) => "Task updated and re-submitted for approval.",
    };
    let item = if patch { Some(one(&mut tx, &a.company.id, &id).await?) } else { None };
    tx.commit().await?;
    Ok(match item {
        Some(item) => ok_with(&Message::general(text), &item),
        None => ok_message(text),
    })
}

/// `PUT tasks/{task_id}/`.
pub async fn put(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    edit(st, user, raw, id, body, false).await
}

/// `PATCH tasks/{task_id}/`.
pub async fn patch(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    edit(st, user, raw, id, body, true).await
}

/// `DELETE tasks/{task_id}/`.
pub async fn remove(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let wanted = wanted(raw.as_deref());
    let a = actor::manager(&mut tx, user.id(), wanted.as_deref(), DELETE).await?;
    locked(&mut tx, &a.company.id, &id).await?;
    let now = now_micros();
    changes::soft_delete(&mut tx, &id, user.id(), now).await?;
    tx.commit().await?;
    let at = whole_second(now).format("%Y-%m-%dT%H:%M:%SZ").to_string();
    Ok(ok_with(&Message::general("Task deleted successfully."), &json!({"task_id": id, "deleted_at": at})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_clears_the_review_and_deactivates() {
        let c = waiting();
        assert_eq!(c.get("active"), Some(&Val::Bool(false)));
        assert_eq!(c.get("approval_status"), Some(&Val::Text(Some("pending".into()))));
        for column in ["rejection_reason", "reviewed_by_admin_id"] {
            assert_eq!(c.get(column), Some(&Val::Text(None)));
        }
        assert_eq!(c.get("reviewed_at"), Some(&Val::Time(None)));
        assert_eq!(c.set.len(), 5);
    }
}
