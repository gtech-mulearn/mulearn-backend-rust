//! Mentors' task proposals (Django api/dashboard/mentor/task_views.py and
//! task_serializers.py): the group dropdown, the list and one proposal
//! here, the writes in [`write`].
//!
//! A proposal is a `task_list` row the mentor requested; it becomes a live
//! task only through the tasks module's review. The rows render as the
//! company task list does (`MentorTaskListSerializer` mirrors it field for
//! field). The groups a mentor may propose for are those of their IG grants
//! (all active groups with the global scope; W4-MEN-9).

pub mod write;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use companies::company_tasks::{FROM, LIST, Row, SELECT};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged;
use platform::pagination::{PageQuery, query_last};
use platform::sql::{Arg, Where, fetch_in};
use serde_json::{Value, json};
use sqlx::MySqlConnection;
use tasks::skills;

use crate::model::Tier;
use crate::{MentorsState, access, scopes};

/// Django's text for a proposal that is not the caller's.
pub const NOT_FOUND: &str = "Task not found.";

/// The groups `user_id` may propose tasks for, as `(id, name)`: every
/// active group with the global scope, else those of their IG grants.
///
/// # Errors
/// A failed query.
pub async fn groups(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Vec<(String, String)>> {
    let held = scopes::of(conn, user_id).await?;
    if held.iter().any(|s| s.tier() == Some(Tier::Mentor)) {
        return sqlx::query_as("SELECT id, name FROM interest_group WHERE status = 'active' ORDER BY id")
            .fetch_all(conn)
            .await;
    }
    let ids: Vec<String> = scopes::ids(&held, Tier::Ig).into_iter().collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    fetch_in(conn, "SELECT id, name FROM interest_group WHERE id IN ({ids}) ORDER BY id", &[], &ids).await
}

/// GET `tasks/ig-dropdown/`.
///
/// # Errors
/// 403 without the Mentor role, or a failed query.
pub async fn dropdown(State(st): State<MentorsState>, user: AuthUser) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let data: Vec<Value> =
        groups(&mut conn, user.id()).await?.into_iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    Ok(ok(&data))
}

/// The list's filter: the caller's live proposals, `approval_status` and
/// the search box.
///
/// ```
/// let w = mentors::proposals::filter("m", Some("approval_status=pending&search=x"));
/// assert!(w.sql().starts_with("t.requested_by = ? AND t.is_deleted = 0 AND t.approval_status = ?"));
/// assert_eq!(w.args().len(), 9);
/// ```
pub fn filter(user_id: &str, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("t.requested_by = ? AND t.is_deleted = 0", [Arg::Str(user_id.to_owned())]);
    if let Some(status) = query_last(raw, "approval_status").filter(|s| !s.is_empty()) {
        w.and("t.approval_status = ?", [Arg::Str(status)]);
    }
    let cols = ["t.hashtag", "t.title", "t.description", "t.karma", "g.name", "ty.title", "t.approval_status"];
    w.search(&cols, PageQuery::parse(raw).search.as_deref());
    w
}

/// GET `tasks/`.
///
/// # Errors
/// 403 without the Mentor role, or a failed query.
pub async fn list(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let w = filter(user.id(), raw.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    let linked = skills::of_tasks(&st.core.pool, &ids).await?;
    let data: Vec<Value> = page.rows.iter().map(|r| r.json(&linked)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// GET `tasks/{id}/`.
///
/// # Errors
/// 403 without the Mentor role, Django's coded 404, or a failed query.
pub async fn detail(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let sql = format!("{SELECT} {FROM} WHERE t.id = ? AND t.requested_by = ? AND t.is_deleted = 0");
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(&id)
        .bind(user.id())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    let linked = skills::of_tasks(&mut *conn, &[id.as_str()]).await?;
    Ok(ok(&row.json(&linked)))
}
