//! Task types: `GET, POST dashboard/task/list-task-type/` and
//! `PUT, DELETE dashboard/task/task-type/{id}/`.
//!
//! - The list is login-only (owner decision Q10: Django granted it to Admins,
//!   Company and Mentor; the rule table never grants on a data role, and the
//!   titles are public reference data). Writes need `task.admin`.
//! - Only the method and path pairs that work are routed; the other four
//!   answer 405 (W2-TSK-1: Django answered 500).
//! - The error shapes stay Django's (W2-TSK-24): POST puts the field errors
//!   in `message.general`, PUT in `response`. Titles are not unique, as in
//!   Django.
//! - DELETE is refused while a task or a company task template uses the type
//!   (W2-TSK-2: Django's cascade deleted every task of the type and its
//!   karma history).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, CharSpec, Errors};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::permission::Permission;
use platform::sql::Where;
use platform::time::{drf_datetime, now_micros};
use serde::Serialize;

use crate::TasksState;

/// `task_type.title`.
const TITLE: CharSpec = CharSpec::text(75);

const LIST: List<'static> = List {
    count_from: "FROM task_type t",
    select: "SELECT t.id, t.title, uu.full_name AS updated_by, t.updated_at, cu.full_name AS created_by, t.created_at
             FROM task_type t LEFT JOIN user uu ON uu.id = t.updated_by LEFT JOIN user cu ON cu.id = t.created_by",
    // Django sorts the two users by their id, not their name.
    sort: SortMap(&[
        ("title", &["t.title"]),
        ("updated_by", &["t.updated_by"]),
        ("created_by", &["t.created_by"]),
        ("updated_at", &["t.updated_at"]),
        ("created_at", &["t.created_at"]),
    ]),
    tiebreak: "t.id",
    default_order: "t.id ASC",
};

/// A row of the list (`TasktypeSerializer`).
#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    title: String,
    updated_by: Option<String>,
    updated_at: NaiveDateTime,
    created_by: Option<String>,
    created_at: NaiveDateTime,
}

#[derive(Serialize)]
struct Item<'a> {
    id: &'a str,
    title: &'a str,
    updated_by: Option<&'a str>,
    updated_at: String,
    created_by: Option<&'a str>,
    created_at: String,
}

impl<'a> From<&'a Row> for Item<'a> {
    fn from(r: &'a Row) -> Self {
        Self {
            id: &r.id,
            title: &r.title,
            updated_by: r.updated_by.as_deref(),
            updated_at: drf_datetime(r.updated_at),
            created_by: r.created_by.as_deref(),
            created_at: drf_datetime(r.created_at),
        }
    }
}

/// `GET dashboard/task/list-task-type/`.
pub async fn list(State(st): State<TasksState>, _user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut w = Where::default();
    w.search(&["t.title"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let items: Vec<Item<'_>> = page.rows.iter().map(Item::from).collect();
    Ok(paged::respond(&items, &page.pagination))
}

/// The title of a create or edit body, or the serializer's errors.
fn title(body: &Body) -> Result<String, Errors> {
    if let Some(errors) = body.shape_errors() {
        return Err(errors);
    }
    let mut errors = Errors::default();
    match body.char("title", &TITLE, true) {
        Ok(Some(title)) => return Ok(title),
        Ok(None) => errors.add("title", platform::form::REQUIRED),
        Err(message) => errors.add("title", message),
    }
    Err(errors)
}

/// `POST dashboard/task/list-task-type/`.
pub async fn create(
    State(st): State<TasksState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskAdmin).await?;
    let body = Body::parse(&headers, &bytes)?;
    let title = title(&body).map_err(Errors::into_general_error)?;
    let now = now_micros();
    sqlx::query(
        "INSERT INTO task_type (id, title, updated_by, updated_at, created_by, created_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&title)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&st.core.pool)
    .await?;
    Ok(envelope::ok_message("Task type added successfully"))
}

/// `PUT dashboard/task/task-type/{id}/`.
pub async fn edit(
    State(st): State<TasksState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskAdmin).await?;
    let body = Body::parse(&headers, &bytes)?;
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM task_type WHERE id = ?").bind(&id).fetch_optional(&st.core.pool).await?;
    let found = found.ok_or_else(|| ApiError::bad("task type not found"))?;
    let title = title(&body).map_err(Errors::into_response_error)?;
    sqlx::query("UPDATE task_type SET title = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&title)
        .bind(user.id())
        .bind(now_micros())
        .bind(&found)
        .execute(&st.core.pool)
        .await?;
    Ok(envelope::ok_message(format!("{title} updated successfully")))
}

/// What still uses a type: `(label, SQL count)`.
const USES: [(&str, &str); 2] = [
    ("tasks", "SELECT COUNT(*) FROM task_list WHERE type_id = ?"),
    ("company task templates", "SELECT COUNT(*) FROM company_task_template WHERE type_id = ?"),
];

/// The refusal for a type still in use, or `None`.
fn in_use(counts: &[(&str, i64)]) -> Option<String> {
    let used: Vec<String> = counts.iter().filter(|(_, n)| *n > 0).map(|(label, n)| format!("{label}: {n}")).collect();
    (!used.is_empty()).then(|| format!("This task type is in use ({}) and cannot be deleted.", used.join(", ")))
}

/// `DELETE dashboard/task/task-type/{id}/`: refused while in use.
pub async fn remove(State(st): State<TasksState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskAdmin).await?;
    let mut tx = st.core.pool.begin().await?;
    // The row lock makes an insert that refers to the type wait for the
    // delete, so nothing starts using it between the counts and the delete.
    let row: Option<(String, String)> = sqlx::query_as("SELECT id, title FROM task_type WHERE id = ? FOR UPDATE")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await?;
    let (found, title) = row.ok_or_else(|| ApiError::bad("task type doesnt exist"))?;
    let mut counts = Vec::with_capacity(USES.len());
    for (label, sql) in USES {
        let n: i64 = sqlx::query_scalar(sql).bind(&found).fetch_one(&mut *tx).await?;
        counts.push((label, n));
    }
    if let Some(text) = in_use(&counts) {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM task_type WHERE id = ?").bind(&found).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(format!("{title} Deleted Successfully")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: &serde_json::Value) -> Body {
        Body::from_json(v.as_object().cloned().unwrap_or_default())
    }

    #[test]
    fn in_use_names_every_reference() {
        assert_eq!(in_use(&[("tasks", 0), ("company task templates", 0)]), None);
        assert_eq!(
            in_use(&[("tasks", 2), ("company task templates", 1)]).as_deref(),
            Some("This task type is in use (tasks: 2, company task templates: 1) and cannot be deleted.")
        );
        assert_eq!(
            in_use(&[("tasks", 0), ("company task templates", 3)]).as_deref(),
            Some("This task type is in use (company task templates: 3) and cannot be deleted.")
        );
    }

    #[test]
    fn title_is_required_trimmed_and_bounded() {
        assert_eq!(title(&body(&json!({"title": "  Quiz "}))).ok().as_deref(), Some("Quiz"));
        let missing = title(&body(&json!({}))).err().map(|e| e.0);
        assert_eq!(missing, json!({"title": ["This field is required."]}).as_object().cloned());
        let long = title(&body(&json!({"title": "x".repeat(76)}))).err().map(|e| e.0);
        assert_eq!(long, json!({"title": ["Ensure this field has no more than 75 characters."]}).as_object().cloned());
        assert!(title(&body(&json!({"title": ""}))).is_err());
    }
}
