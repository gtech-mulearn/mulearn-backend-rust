//! The intern's own tasks (Django `tasks/tasks_views.py`
//! `InternTaskMineAPI`, `InternTaskDetailAPI`, `InternTaskSubmitAPI`;
//! `tasks/serializers.py` `InternTaskSerializer`).
//!
//! A submit stores `output_link` only as an absolute http or https URL of
//! at most 500 characters (F-Q5, W4-INT-3), and stamps `updated_at` and
//! `updated_by` (W4-INT-15).

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::form::{Body, http_url_ok};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::py;
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::model::{COMPLETED, INTERN_EDITABLE};
use crate::{InternsState, access, member, refs};

/// "Task not found."
pub const NOT_FOUND: &str = "Task not found.";
/// The `output_link` rule's message (W4-INT-3).
pub const BAD_LINK: &str = "output_link must be an absolute http or https URL of at most 500 characters.";

const FROM: &str = "FROM intern_task t JOIN `user` ua ON ua.id = t.assigned_to JOIN `user` uc ON uc.id = t.created_by";

/// The serializer's columns.
const SELECT: &str = "SELECT t.id, t.title, t.description, t.category, t.hashtag, t.complexity, t.assigned_to, \
     ua.full_name AS assigned_to_name, t.status, t.deadline, t.remark, t.team_id, t.karma_awarded, t.output_link, \
     t.is_verified, t.verified_by_id, t.created_by, uc.full_name AS created_by_name, t.created_at, t.updated_at \
     FROM intern_task t JOIN `user` ua ON ua.id = t.assigned_to JOIN `user` uc ON uc.id = t.created_by";

/// One `intern_task` row as `InternTaskSerializer` shows it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Task {
    id: String,
    title: String,
    description: String,
    category: String,
    hashtag: Option<String>,
    complexity: String,
    assigned_to: String,
    assigned_to_name: Option<String>,
    status: String,
    deadline: NaiveDate,
    remark: Option<String>,
    team_id: Option<String>,
    karma_awarded: Option<i32>,
    output_link: Option<String>,
    is_verified: Option<bool>,
    verified_by_id: Option<String>,
    created_by: String,
    created_by_name: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

impl Task {
    fn json(&self, teams: &std::collections::HashMap<String, refs::TeamRef>) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "description": self.description,
            "category": self.category,
            "hashtag": self.hashtag,
            "complexity": self.complexity,
            "assigned_to": self.assigned_to,
            "assigned_to_name": self.assigned_to_name,
            "status": self.status,
            "deadline": self.deadline.to_string(),
            "remark": self.remark,
            "team": refs::team_json(teams, self.team_id.as_deref()),
            "karma_awarded": self.karma_awarded,
            "output_link": self.output_link,
            "is_verified": self.is_verified,
            "verified_by": self.verified_by_id,
            "created_by": self.created_by,
            "created_by_name": self.created_by_name,
            "created_at": drf_datetime(self.created_at),
            "updated_at": drf_datetime(self.updated_at),
        })
    }
}

/// The rows as JSON, their teams loaded in one query.
async fn render(pool: &MySqlPool, rows: &[Task]) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<&str> = rows.iter().filter_map(|t| t.team_id.as_deref()).collect();
    let teams = refs::teams(pool, &ids).await?;
    Ok(rows.iter().map(|t| t.json(&teams)).collect())
}

/// `GET tasks/mine/`: the caller's tasks of the current team and from
/// before teams; `all=true` (or `1`) adds earlier teams.
pub async fn mine(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let mut w = Where::default();
    w.and("t.assigned_to = ?", [Arg::Str(me.to_owned())]);
    let all = query_last(raw.as_deref(), "all").unwrap_or_default().to_lowercase();
    if !matches!(all.as_str(), "true" | "1") {
        match member::current(&mut *st.core.pool.acquire().await?, me).await? {
            Some(link) => w.and("(t.team_id = ? OR t.team_id IS NULL)", [Arg::Str(link.team_id)]),
            None => w.and("t.team_id IS NULL", []),
        };
    }
    w.search(&["t.title", "t.status"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let list = List {
        count_from: FROM,
        select: SELECT,
        sort: SortMap(&[("created_at", &["t.created_at"]), ("status", &["t.status"])]),
        tiebreak: "t.id",
        default_order: "t.created_at DESC, t.id",
    };
    let page = list.fetch::<Task>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data = render(&st.core.pool, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET tasks/{id}/detail/`: one of the caller's tasks, from any team.
pub async fn detail(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let sql = format!("{SELECT} WHERE t.id = ? AND t.assigned_to = ?");
    let task: Task = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(&id)
        .bind(user.id())
        .fetch_optional(&st.core.pool)
        .await?
        .ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let mut data = render(&st.core.pool, std::slice::from_ref(&task)).await?;
    Ok(ok(&data.pop().unwrap_or(Value::Null)))
}

/// Whether an intern may store `value` as `output_link`: blank clears it;
/// otherwise an absolute http or https URL of at most 500 characters.
///
/// ```
/// use interns::tasks::link_ok;
/// use serde_json::json;
/// assert!(link_ok(&json!("https://github.com/x/y/pull/1")));
/// assert!(link_ok(&json!("")));
/// assert!(!link_ok(&json!("javascript:alert(1)")));
/// assert!(!link_ok(&json!(format!("https://a.org/{}", "x".repeat(490)))));
/// assert!(!link_ok(&json!(5)));
/// ```
pub fn link_ok(value: &Value) -> bool {
    match value {
        Value::String(s) => s.is_empty() || (s.chars().count() <= 500 && http_url_ok(s)),
        _ => false,
    }
}

/// The submit body's refusal, if any, in Django's order. `stored` is the
/// task's current link.
///
/// ```
/// use interns::tasks::submit_error;
/// use serde_json::json;
/// assert_eq!(submit_error(None, None, None).unwrap(), "At least one of status or output_link is required.");
/// assert!(submit_error(Some(&json!("OVERDUE")), None, None).unwrap().starts_with("Invalid status 'OVERDUE'. Valid values: ['IN_PROGRESS'"));
/// assert_eq!(submit_error(Some(&json!("COMPLETED")), None, None).unwrap(), "output_link is required when marking a task as COMPLETED.");
/// assert_eq!(submit_error(Some(&json!("COMPLETED")), None, Some("https://x.org")), None);
/// assert_eq!(submit_error(None, Some(&json!("ftp://x")), None).unwrap(), interns::tasks::BAD_LINK);
/// ```
pub fn submit_error(status: Option<&Value>, link: Option<&Value>, stored: Option<&str>) -> Option<String> {
    let status = status.filter(|s| py::truthy(s));
    let link = link.filter(|l| !l.is_null());
    if status.is_none() && link.is_none() {
        return Some("At least one of status or output_link is required.".into());
    }
    if let Some(s) = status
        && !s.as_str().is_some_and(|s| INTERN_EDITABLE.contains(&s))
    {
        let valid: Vec<String> = INTERN_EDITABLE.iter().map(|v| format!("'{v}'")).collect();
        return Some(format!("Invalid status '{}'. Valid values: [{}]", py::to_str(s), valid.join(", ")));
    }
    if link.is_some_and(|l| !link_ok(l)) {
        return Some(BAD_LINK.into());
    }
    let resolved = link.and_then(Value::as_str).filter(|l| !l.is_empty()).or(stored.filter(|l| !l.is_empty()));
    if status.and_then(Value::as_str) == Some(COMPLETED) && resolved.is_none() {
        return Some("output_link is required when marking a task as COMPLETED.".into());
    }
    None
}

/// `PATCH tasks/{id}/` and `PATCH tasks/{id}/submit/`: the caller sets
/// their own task's status and link.
pub async fn submit(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let link = member::current(&mut tx, me).await?;
    if let Some(error) = member::working_error(link.as_ref(), st.ist_today()) {
        return Err(ApiError::bad(error));
    }
    let old: (Option<bool>, String, Option<String>) = sqlx::query_as(
        "SELECT is_verified, status, output_link FROM intern_task WHERE id = ? AND assigned_to = ? FOR UPDATE",
    )
    .bind(&id)
    .bind(me)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let (verified, old_status, old_link) = old;
    if verified == Some(true) {
        return Err(ApiError::bad("Task is already verified and cannot be modified."));
    }
    let body = Body::parse_object(&headers, &bytes)?;
    if let Some(error) = submit_error(body.get("status"), body.get("output_link"), old_link.as_deref()) {
        return Err(ApiError::bad(error));
    }
    let status = body.get("status").filter(|s| py::truthy(s)).and_then(Value::as_str).unwrap_or(&old_status).to_owned();
    let new_link = match body.get("output_link").filter(|l| !l.is_null()) {
        Some(l) => l.as_str().map(str::to_owned),
        None => old_link.clone(),
    };
    sqlx::query("UPDATE intern_task SET status = ?, output_link = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&status)
        .bind(&new_link)
        .bind(me)
        .bind(st.now())
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit::record(
        &mut tx,
        Entry {
            action: Action::InternTaskUpdate,
            actor_id: me,
            subject_id: Some(me),
            ig_id: None,
            entity_name: "intern_task",
            entity_id: &id,
            old_data: Some(json!({"status": old_status, "output_link": old_link})),
            new_data: Some(json!({"status": status, "output_link": new_link})),
            remarks: None,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(ok_message("Task status updated successfully."))
}
