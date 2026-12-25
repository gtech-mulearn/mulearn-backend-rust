//! Proposal writes (Django `MentorTaskListCreateAPI.post` and
//! `MentorTaskDetailAPI.put`, `delete`, task_views.py:117-343, with
//! `MentorTaskCreateSerializer` and `MentorTaskUpdateSerializer`).
//!
//! A proposal waits, inactive, for an Admin's review; an edit sends it back
//! to waiting with the review cleared. Only a pending proposal may be
//! deleted, compared in SQL; the delete is logged as the tasks module logs
//! one. The hashtag and karma rules are the tasks module's (W4-MEN-24): a
//! hashtag starts with `#` and is free (deleted tasks' included), karma is
//! at least 1.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, CharSpec, Errors};
use platform::time::{now_micros, whole_second};
use sqlx::MySqlConnection;
use tasks::changes::{self, Changes, Val};
use tasks::fields::{int, key, text};
use tasks::row::{Scope, load};
use tasks::rules::{self, KARMA_MIN, USAGE_MIN};
use tasks::skills;
use tasks::snapshot::{self, Log};

use super::NOT_FOUND;
use crate::model::Tier;
use crate::{MentorsState, access, scopes};

/// The keys of `MentorTaskCreateSerializer`, with the view's `skill_ids`
/// (`created_by` and `updated_by` are overwritten).
pub const CREATE_KEYS: &[&str] = &[
    "hashtag",
    "title",
    "karma",
    "usage_count",
    "description",
    "type",
    "level",
    "ig",
    "created_by",
    "updated_by",
    "skill_ids",
];

/// The keys of `MentorTaskUpdateSerializer`, with `skill_ids`.
pub const UPDATE_KEYS: &[&str] =
    &["hashtag", "title", "karma", "usage_count", "description", "type", "level", "ig", "updated_by", "skill_ids"];

/// The refusal of a group the mentor holds no grant on.
pub const NOT_ASSIGNED: &str = "You are not assigned as a mentor for this Interest Group.";

const HASHTAG: CharSpec = CharSpec::text(75);
const TITLE: CharSpec = CharSpec::text(75);

/// The checked columns and skills of a create (`full`) or an edit of
/// `task`.
async fn form(
    conn: &mut MySqlConnection,
    body: &Body,
    me: &str,
    task: Option<&str>,
) -> ApiResult<(Changes, Option<Vec<String>>)> {
    let full = task.is_none();
    let mut e = Errors::default();
    let mut c = Changes::default();
    if let Some(Some(given)) = text(body, "hashtag", &HASHTAG, full, &mut e) {
        match companies::company_tasks::form::hashtag(&given) {
            Err(m) => e.add("hashtag", m),
            Ok(tag) => match rules::hashtag_clash(conn, &tag, task).await? {
                Some(clash) => e.add("hashtag", clash),
                None => c.put("hashtag", Val::Text(Some(tag))),
            },
        }
    }
    if let Some(Some(title)) = text(body, "title", &TITLE, full, &mut e) {
        match crate::form::safe_text(&title) {
            Ok(()) => c.put("title", Val::Text(Some(title))),
            Err(m) => e.add("title", m),
        }
    }
    int(body, "karma", "karma", (true, KARMA_MIN), false, &mut c, &mut e);
    int(body, "usage_count", "usage_count", (false, USAGE_MIN), false, &mut c, &mut e);
    if body.get("description").is_some() {
        match crate::form::long_text(body, "description", 5000) {
            Ok(d) => c.put("description", Val::Text(d)),
            Err(m) => e.add("description", m),
        }
    }
    key(conn, body, "type", "type_id", true, full, &mut c, &mut e).await?;
    key(conn, body, "level", "level_id", false, full, &mut c, &mut e).await?;
    key(conn, body, "ig", "ig_id", true, full, &mut c, &mut e).await?;
    if let Some(Val::Text(Some(ig))) = c.get("ig_id").cloned()
        && !scopes::holds(conn, me, Tier::Mentor, None).await?
        && !scopes::holds(conn, me, Tier::Ig, Some(&ig)).await?
    {
        e.add("ig", NOT_ASSIGNED);
    }
    let skill_ids = skills::staff_ids(body);
    if let Some(m) = skill_ids.as_deref().and_then(skills::too_many) {
        e.add("skill_ids", m);
    }
    if e.is_empty() { Ok((c, skill_ids)) } else { Err(e.into_message_error()) }
}

/// POST `tasks/`.
///
/// # Errors
/// The gates, DRF's field errors, or a failed write.
pub async fn create(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    crate::form::strict(&body, CREATE_KEYS)?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let (checked, skill_ids) = form(&mut tx, &body, me, None).await?;
    let now = now_micros();
    let mut columns = Changes::defaults();
    columns.apply(checked);
    columns.put("active", Val::Bool(false));
    columns.put("approval_status", Val::Text(Some("pending".into())));
    columns.put("requested_by", Val::Text(Some(me.into())));
    columns.put("requested_at", Val::Time(Some(whole_second(now))));
    let id = uuid::Uuid::new_v4().to_string();
    changes::insert(&mut tx, &id, &columns, me, now).await.map_err(rules::clash)?;
    if let Some(ids) = skill_ids.filter(|ids| !ids.is_empty()) {
        skills::replace(&mut tx, &id, &ids, me).await?;
    }
    tx.commit().await?;
    Ok(ok_message("Task submitted for approval."))
}

/// Locks the caller's live proposal `id`; its approval status and whether
/// it is pending (compared in SQL, as the column compares).
async fn lock_own(conn: &mut MySqlConnection, id: &str, me: &str) -> ApiResult<(String, bool)> {
    sqlx::query_as(
        "SELECT approval_status, approval_status = 'pending' FROM task_list \
         WHERE id = ? AND requested_by = ? AND is_deleted = 0 FOR UPDATE",
    )
    .bind(id)
    .bind(me)
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| ApiError::coded(404, NOT_FOUND))
}

/// PUT `tasks/{id}/` (partial): the proposal goes back to waiting.
///
/// # Errors
/// The gates, Django's coded 404, DRF's field errors, or a failed write.
pub async fn put(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    lock_own(&mut tx, &id, me).await?;
    crate::form::strict(&body, UPDATE_KEYS)?;
    let (mut columns, skill_ids) = form(&mut tx, &body, me, Some(&id)).await?;
    columns.apply(companies::company_tasks::write::waiting());
    changes::update(&mut tx, &id, &columns, me, now_micros()).await.map_err(rules::clash)?;
    if let Some(ids) = skill_ids {
        skills::replace(&mut tx, &id, &ids, me).await?;
    }
    tx.commit().await?;
    Ok(ok_message("Task updated and re-submitted for approval."))
}

/// DELETE `tasks/{id}/`: a pending proposal only, soft-deleted and logged.
///
/// # Errors
/// The gates, Django's coded 404, the status refusal, or a failed write.
pub async fn delete(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let (status, pending) = lock_own(&mut tx, &id, me).await?;
    if !pending {
        return Err(ApiError::bad(format!(
            "Cannot delete a task with status '{status}'. Only pending tasks can be deleted."
        )));
    }
    let task = load(&mut tx, &id, Scope::Live, true).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    let old = snapshot::of(&mut tx, &task, None).await?;
    changes::soft_delete(&mut tx, &id, me, now_micros()).await?;
    let saved = load(&mut tx, &id, Scope::Any, false).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    let new = snapshot::of(&mut tx, &saved, None).await?;
    let log = Log {
        action: Action::TaskDelete,
        task: &saved,
        actor: me,
        subject: Some(me),
        old: Some(old),
        new: Some(new),
        remarks: "Task soft-deleted by Mentor",
    };
    snapshot::record(&mut tx, log).await?;
    tx.commit().await?;
    Ok(ok_message("Task deleted successfully."))
}
