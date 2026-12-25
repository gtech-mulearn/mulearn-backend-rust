//! `POST tasks/`, `PATCH tasks/{id}/` and `DELETE tasks/{id}/`.
//!
//! An edit that unverifies a task, or changes a verified task's status,
//! takes its karma back first (`revoke_intern_task_karma`). Each edit
//! stamps `updated_by` and `updated_at` (W4-INT-15).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use notify::dispatch::Outbox;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::Body;
use platform::sql::Arg;
use serde_json::{Map, Value, json};

use super::form::{Fields, fields, validate};
use super::{NOT_FOUND, Row, locked};
use crate::InternsState;
use crate::karma::{self, VerifiedTask};
use crate::manage::Scope;
use crate::model::NOT_STARTED;

/// The columns an edit sets, with their values, in the serializer's order.
fn sets(f: &Fields, team_id: Option<&str>, assignee: Option<&str>, iso_week: Option<u32>) -> Vec<(&'static str, Arg)> {
    let text = |v: &Option<String>| v.clone().map(Arg::Str);
    let mut out: Vec<(&'static str, Option<Arg>)> = vec![
        ("title", text(&f.title)),
        ("description", text(&f.description)),
        ("category", text(&f.category)),
        ("hashtag", text(&f.hashtag)),
        ("complexity", text(&f.complexity)),
        ("assigned_to", assignee.map(|a| Arg::Str(a.to_owned()))),
        ("team_id", team_id.map(|t| Arg::Str(t.to_owned()))),
        ("status", text(&f.status)),
        ("remark", f.remark.clone().map(Arg::MaybeStr)),
        ("deadline", f.deadline.map(Arg::Date)),
        ("iso_week", iso_week.map(|w| Arg::Int(i64::from(w)))),
        ("output_link", f.output_link.clone().map(Arg::MaybeStr)),
    ];
    out.push(("is_verified", f.is_verified.map(Arg::Bool)));
    out.into_iter().filter_map(|(c, a)| a.map(|a| (c, a))).collect()
}

/// Whether an edit takes a verified task's karma back: it sends
/// `is_verified: false`, or another status.
///
/// ```
/// use interns::manage::tasks::write::reverts;
/// assert!(reverts(Some(true), Some(false), None, "COMPLETED"));
/// assert!(reverts(Some(true), None, Some("IN_PROGRESS"), "COMPLETED"));
/// assert!(!reverts(Some(true), None, Some("COMPLETED"), "COMPLETED"));
/// assert!(!reverts(Some(false), Some(false), Some("IN_PROGRESS"), "COMPLETED"));
/// ```
pub fn reverts(verified: Option<bool>, sent: Option<bool>, status: Option<&str>, stored: &str) -> bool {
    verified == Some(true) && (sent == Some(false) || status.is_some_and(|s| s != stored))
}

/// `POST tasks/`.
pub async fn create(
    State(st): State<InternsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let f = fields(&body, true).map_err(platform::form::Errors::into_response_error)?;
    let mut conn = st.core.pool.acquire().await?;
    let c = validate(&mut conn, &scope, None, &f, (st.ist_today(), st.utc_today()))
        .await?
        .map_err(platform::form::Errors::into_response_error)?;
    let now = st.now();
    let team = c.team_id.clone();
    sqlx::query(
        "INSERT INTO intern_task (id, title, description, assigned_to, team_id, category, hashtag, status, complexity, \
         deadline, iso_week, is_archived, created_by, created_at, updated_by, updated_at, karma_awarded, output_link, \
         is_verified, verified_by_id, remark) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?, ?, 0, ?, ?, NULL, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&f.title)
    .bind(&f.description)
    .bind(&c.assignee)
    .bind(team)
    .bind(&f.category)
    .bind(&f.hashtag)
    .bind(f.status.as_deref().unwrap_or(NOT_STARTED))
    .bind(&f.complexity)
    .bind(f.deadline)
    .bind(c.iso_week)
    .bind(&scope.actor)
    .bind(now)
    .bind(&scope.actor)
    .bind(now)
    .bind(f.output_link.clone().flatten())
    .bind(f.is_verified.unwrap_or(false))
    .bind(f.remark.clone().flatten())
    .execute(&mut *conn)
    .await?;
    Ok(ok_message("Task created successfully."))
}

/// The audit's `old_data`.
fn old_data(t: &Row) -> Value {
    json!({
        "title": t.title, "description": t.description, "category": t.category, "hashtag": t.hashtag,
        "complexity": t.complexity, "assigned_to_id": t.assigned_to, "status": t.status,
    })
}

/// `new_data`: the body's values of the keys `old_data` has, as sent.
///
/// ```
/// use interns::manage::tasks::write::new_data;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = Body::from_json(json!({"remark": "r", "title": " T ", "status": "ON_HOLD"}).as_object().unwrap().clone());
/// let old = json!({"title": "a", "status": "b"});
/// assert_eq!(new_data(&body, &old), json!({"title": " T ", "status": "ON_HOLD"}));
/// ```
pub fn new_data(body: &Body, old: &Value) -> Value {
    let mut out = Map::new();
    for key in body.keys() {
        if old.get(key).is_some()
            && let Some(v) = body.get(key)
        {
            out.insert(key.to_owned(), v.clone());
        }
    }
    Value::Object(out)
}

/// `PATCH tasks/{id}/`: a partial edit of a task in scope.
pub async fn edit(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    let Some(task) = locked(&mut tx, &scope, &id).await? else { return Err(ApiError::bad(NOT_FOUND)) };
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let f = fields(&body, false).map_err(platform::form::Errors::into_response_error)?;
    let c = validate(&mut tx, &scope, Some(&task), &f, (st.ist_today(), st.utc_today()))
        .await?
        .map_err(platform::form::Errors::into_response_error)?;
    let now = st.now();
    let mut set = sets(&f, c.team_id.as_deref(), c.assignee.as_deref(), c.iso_week);
    let mut out = Outbox::new(&st.core);
    if reverts(task.is_verified, f.is_verified, f.status.as_deref(), &task.status) {
        let verified = VerifiedTask {
            id: &task.id,
            title: &task.title,
            assigned_to: &task.assigned_to,
            karma_awarded: task.karma_awarded.map_or(0, i64::from),
        };
        karma::revoke_task(&mut tx, &mut out, verified, &scope.actor).await?;
        set.retain(|(c, _)| *c != "is_verified");
        set.extend([
            ("is_verified", Arg::Bool(false)),
            ("verified_by_id", Arg::MaybeStr(None)),
            ("karma_awarded", Arg::Int(0)),
        ]);
    }
    set.extend([("updated_by", Arg::Str(scope.actor.clone())), ("updated_at", Arg::Time(now))]);
    let columns: Vec<String> = set.iter().map(|(c, _)| format!("{c} = ?")).collect();
    let sql = format!("UPDATE intern_task SET {} WHERE id = ?", columns.join(", "));
    let args: Vec<Arg> = set.into_iter().map(|(_, a)| a).chain([Arg::Str(task.id.clone())]).collect();
    platform::bind_args!(sqlx::query(sqlx::AssertSqlSafe(sql)), &args).execute(&mut *tx).await?;
    let old = old_data(&task);
    let new = new_data(&body, &old);
    if new.as_object().is_some_and(|m| !m.is_empty()) {
        let entry = Entry {
            action: Action::InternTaskUpdate,
            actor_id: &scope.actor,
            subject_id: Some(c.assignee.as_deref().unwrap_or(&task.assigned_to)),
            ig_id: None,
            entity_name: "intern_task",
            entity_id: &task.id,
            old_data: Some(old),
            new_data: Some(new),
            remarks: None,
        };
        audit::record(&mut tx, entry).await?;
    }
    out.commit(tx).await?;
    Ok(ok_message("Task updated successfully."))
}

/// `DELETE tasks/{id}/`: a task in scope that is not verified.
pub async fn delete(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let mut tx = st.core.pool.begin().await?;
    let Some(task) = locked(&mut tx, &scope, &id).await? else { return Err(ApiError::bad(NOT_FOUND)) };
    if task.is_verified == Some(true) {
        return Err(ApiError::bad("Cannot delete a verified task. Revoke verification first."));
    }
    sqlx::query("DELETE FROM intern_task WHERE id = ?").bind(&task.id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(ok_message("Task deleted successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_sets_only_what_was_sent() {
        let f = Fields { title: Some("T".into()), remark: Some(None), is_verified: Some(false), ..Fields::default() };
        let cols: Vec<&str> = sets(&f, Some("tm"), None, Some(5)).into_iter().map(|(c, _)| c).collect();
        assert_eq!(cols, ["title", "team_id", "remark", "iso_week", "is_verified"]);
        assert_eq!(sets(&Fields::default(), None, None, None).len(), 0);
    }
}
