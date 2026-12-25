//! `manage-interns/tasks/` (Django `manage/tasks/tasks_views.py`,
//! `ManageInternTaskSerializer`): an Admin manages every task, a Lead the
//! tasks assigned in their team, people who have since left included.
//!
//! A task's `status` is one of `InternTaskStatus` (W4-INT-14). A verify
//! awards at most 100 karma, only to a COMPLETED or WAITING_FOR_REVIEW task
//! (F-Q1, W4-INT-1), and nobody verifies their own task (F-Q2, W4-INT-2).

pub mod form;
pub mod verify;
pub mod write;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::{MySql, MySqlPool, Transaction};

use super::{Scope, UserKey, active_user};
use crate::{InternsState, refs};

/// "Task not found."
pub const NOT_FOUND: &str = "Task not found.";

const FROM: &str = "FROM intern_task t JOIN `user` ua ON ua.id = t.assigned_to";

const SELECT: &str = "SELECT t.id, t.title, t.description, t.category, t.hashtag, t.complexity, t.assigned_to, \
     ua.full_name AS assigned_to_name, ua.muid AS assigned_to_muid, t.status, t.remark, t.team_id, t.deadline, \
     t.iso_week, t.output_link, t.karma_awarded, t.is_verified, t.verified_by_id, t.created_at \
     FROM intern_task t JOIN `user` ua ON ua.id = t.assigned_to";

/// `by_current_members`: the assignee is still a current member of the
/// task's team.
const CURRENT_MEMBER: &str = "EXISTS (SELECT 1 FROM user_intern_team_link cm WHERE cm.user_id = t.assigned_to \
     AND cm.team_id = t.team_id AND cm.is_current = 1)";

/// One task as `ManageInternTaskSerializer` shows it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    /// `intern_task.id`.
    pub id: String,
    /// The title.
    pub title: String,
    /// The description.
    pub description: String,
    /// The category.
    pub category: String,
    /// The hashtag (none before hashtags).
    pub hashtag: Option<String>,
    /// The complexity.
    pub complexity: String,
    /// The assignee.
    pub assigned_to: String,
    assigned_to_name: Option<String>,
    assigned_to_muid: String,
    /// The status.
    pub status: String,
    remark: Option<String>,
    /// The team (none before teams).
    pub team_id: Option<String>,
    deadline: NaiveDate,
    iso_week: i8,
    output_link: Option<String>,
    /// `karma_awarded`.
    pub karma_awarded: Option<i32>,
    /// `is_verified`.
    pub is_verified: Option<bool>,
    verified_by_id: Option<String>,
    created_at: NaiveDateTime,
}

impl Row {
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
            "assigned_to_muid": self.assigned_to_muid,
            "status": self.status,
            "remark": self.remark,
            "team": refs::team_json(teams, self.team_id.as_deref()),
            "deadline": self.deadline.to_string(),
            "iso_week": self.iso_week,
            "output_link": self.output_link,
            "karma_awarded": self.karma_awarded,
            "is_verified": self.is_verified,
            "verified_by_id": self.verified_by_id,
            "created_at": drf_datetime(self.created_at),
        })
    }
}

/// The rows as JSON, their teams loaded in one query.
async fn render(pool: &MySqlPool, rows: &[Row]) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<&str> = rows.iter().filter_map(|t| t.team_id.as_deref()).collect();
    let teams = refs::teams(pool, &ids).await?;
    Ok(rows.iter().map(|t| t.json(&teams)).collect())
}

/// The task `id` in the caller's scope, locked (`select_for_update`).
///
/// # Errors
/// A failed query.
pub async fn locked(tx: &mut Transaction<'_, MySql>, scope: &Scope, id: &str) -> sqlx::Result<Option<Row>> {
    let mut w = Where::default();
    w.and("t.id = ?", [Arg::Str(id.to_owned())]);
    scope.filter(&mut w, "t.team_id");
    let sql = format!("{SELECT} WHERE {} FOR UPDATE OF t", w.sql());
    platform::bind_args!(sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql)), w.args()).fetch_optional(&mut **tx).await
}

/// Whether a `?flag=` asks for it (`true` or `1`, any case).
///
/// ```
/// use interns::manage::tasks::flag;
/// assert!(flag(Some("include_former=TRUE"), "include_former"));
/// assert!(flag(Some("include_former=1"), "include_former"));
/// assert!(!flag(Some("include_former=yes"), "include_former"));
/// assert!(!flag(None, "include_former"));
/// ```
pub fn flag(raw: Option<&str>, key: &str) -> bool {
    matches!(query_last(raw, key).unwrap_or_default().to_lowercase().as_str(), "true" | "1")
}

async fn page(st: &InternsState, raw: Option<&str>, w: &Where, sort: SortMap) -> ApiResult<Response> {
    let list =
        List { count_from: FROM, select: SELECT, sort, tiebreak: "t.id", default_order: "t.created_at DESC, t.id" };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data = render(&st.core.pool, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET tasks/`: the caller's tasks of current members, unless
/// `include_former`; an Admin may pick one `team_id`.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    scope.filter(&mut w, "t.team_id");
    if !flag(raw, "include_former") {
        w.and(CURRENT_MEMBER, []);
    }
    if let Some(team) = query_last(raw, "team_id").filter(|t| !t.is_empty() && scope.admin) {
        w.and("t.team_id = ?", [Arg::Str(team)]);
    }
    w.search(&["t.title", "t.status", "t.category", "ua.full_name"], PageQuery::parse(raw).search.as_deref());
    page(&st, raw, &w, SortMap(&[("created_at", &["t.created_at"]), ("status", &["t.status"])])).await
}

/// `GET tasks/{id}/`: one task in scope, former members included.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let mut w = Where::default();
    w.and("t.id = ?", [Arg::Str(id)]);
    scope.filter(&mut w, "t.team_id");
    let sql = format!("{SELECT} WHERE {} LIMIT 1", w.sql());
    let row = platform::bind_args!(sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql)), w.args())
        .fetch_optional(&st.core.pool)
        .await?
        .ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    let mut data = render(&st.core.pool, std::slice::from_ref(&row)).await?;
    Ok(ok(&data.pop().unwrap_or(Value::Null)))
}

/// `GET tasks/by-intern/{muid}/`: one person's tasks in scope.
pub async fn by_intern(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(muid): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let Some(person) = active_user(&st.core.pool, UserKey::Muid, &muid).await? else {
        return Err(ApiError::bad(format!("User with muid '{muid}' not found.")));
    };
    let raw = raw.as_deref();
    let mut w = Where::default();
    scope.filter(&mut w, "t.team_id");
    w.and("t.assigned_to = ?", [Arg::Str(person)]);
    w.search(&["t.title", "t.status", "t.category"], PageQuery::parse(raw).search.as_deref());
    let sort = SortMap(&[("created_at", &["t.created_at"]), ("status", &["t.status"]), ("deadline", &["t.deadline"])]);
    page(&st, raw, &w, sort).await
}
