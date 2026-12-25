//! The intern's monthly reviews (Django `monthly_review/monthly_review_views.py`
//! `InternMonthlyReviewAPI`, `InternMonthlyReviewPrefillAPI`,
//! `InternMonthlyReviewCurrentAPI`, `InternMonthlyReviewHistoryAPI`, and
//! `leave.py`).
//!
//! `leave_days` is worked out on read from approved leave clipped to the
//! month; working from home is not leave (F-Q7, W4-INT-20). `PATCH
//! monthly-reviews/` and `POST monthly-reviews/{id}/` always answered 400
//! on Django and are not served (W4-INT-12).

pub mod store;
pub mod window;
pub mod write;

use std::collections::HashMap;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::json_text::JsonText;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where, fetch_in};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::{MySqlConnection, MySqlPool};

use self::window::{Window, overlap_days};
use crate::refs;
use crate::{InternsState, access};

/// The columns [`Row`] reads, through alias `r`.
pub const SELECT: &str = "SELECT r.id, r.user_id, r.team_id, CAST(r.year AS SIGNED) AS year, \
     CAST(r.month AS SIGNED) AS month, r.period_start, r.period_end, CAST(r.tasks_completed AS CHAR) AS tasks_completed, \
     r.monthly_review, CAST(r.task_remarks AS CHAR) AS task_remarks, r.blockers, r.suggestions, r.status, r.review_note, \
     r.reviewed_by, r.reviewed_at, r.created_at, r.updated_at FROM intern_monthly_review r";

/// One `intern_monthly_review` row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    /// The id.
    pub id: String,
    /// The intern.
    pub user_id: String,
    /// The team it was submitted in.
    pub team_id: Option<String>,
    /// The reviewed month's year.
    pub year: i64,
    /// The reviewed month.
    pub month: i64,
    /// The month's first day.
    pub period_start: NaiveDate,
    /// The month's last day.
    pub period_end: NaiveDate,
    /// The completed tasks at submission.
    pub tasks_completed: Option<JsonText>,
    /// The review text.
    pub monthly_review: String,
    /// `{rating, learnings, challenges_faced, next_month_plan}`.
    pub task_remarks: Option<JsonText>,
    /// Blockers.
    pub blockers: Option<String>,
    /// Suggestions.
    pub suggestions: Option<String>,
    /// `PENDING`, `APPROVED` or `REJECTED`.
    pub status: String,
    /// The reviewer's note.
    pub review_note: Option<String>,
    /// The reviewer.
    pub reviewed_by: Option<String>,
    /// When it was reviewed.
    pub reviewed_at: Option<NaiveDateTime>,
    /// Submitted at.
    pub created_at: NaiveDateTime,
    /// Last changed at.
    pub updated_at: NaiveDateTime,
}

/// Approved leave rows that count as leave days (not working from home).
const COUNTED_LEAVE: &str = "SELECT user_id, start_date, end_date FROM intern_leave_request \
     WHERE status = 'APPROVED' AND leave_type <> 'WFH' AND start_date <= ? AND end_date >= ? AND user_id IN ({ids})";

/// `leave_days_by_review`: each review's leave days over its own month, in
/// one query for the page.
///
/// # Errors
/// A failed query.
pub async fn leave_days(pool: &MySqlPool, rows: &[Row]) -> sqlx::Result<HashMap<String, i64>> {
    let (Some(from), Some(to)) = (rows.iter().map(|r| r.period_start).min(), rows.iter().map(|r| r.period_end).max())
    else {
        return Ok(HashMap::new());
    };
    let users = refs::unique(&rows.iter().map(|r| r.user_id.as_str()).collect::<Vec<_>>());
    let leaves: Vec<(String, NaiveDate, NaiveDate)> =
        fetch_in(pool, COUNTED_LEAVE, &[Arg::Date(to), Arg::Date(from)], &users).await?;
    Ok(rows
        .iter()
        .map(|r| {
            let days = leaves
                .iter()
                .filter(|(u, ..)| *u == r.user_id)
                .map(|(_, s, e)| overlap_days((*s, *e), (r.period_start, r.period_end)))
                .sum();
            (r.id.clone(), days)
        })
        .collect())
}

/// `approved_leave_days`: one intern's leave days in `[from, to]`.
///
/// # Errors
/// A failed query.
pub async fn leave_days_between(pool: &MySqlPool, user_id: &str, from: NaiveDate, to: NaiveDate) -> sqlx::Result<i64> {
    if to < from {
        return Ok(0);
    }
    let leaves: Vec<(String, NaiveDate, NaiveDate)> =
        fetch_in(pool, COUNTED_LEAVE, &[Arg::Date(to), Arg::Date(from)], &[user_id]).await?;
    Ok(leaves.iter().map(|(_, s, e)| overlap_days((*s, *e), (from, to))).sum())
}

/// The rows as `InternMonthlyReviewHistorySerializer` shows them.
///
/// # Errors
/// A failed query.
pub async fn render(pool: &MySqlPool, rows: &[Row]) -> sqlx::Result<Vec<Value>> {
    let teams = refs::teams(pool, &rows.iter().filter_map(|r| r.team_id.as_deref()).collect::<Vec<_>>()).await?;
    let users = refs::users(pool, &rows.iter().filter_map(|r| r.reviewed_by.as_deref()).collect::<Vec<_>>()).await?;
    let leave = leave_days(pool, rows).await?;
    let json = |v: &Option<JsonText>| v.as_ref().map_or(Value::Null, |j| j.0.clone());
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "year": r.year,
                "month": r.month,
                "period_start": r.period_start.to_string(),
                "period_end": r.period_end.to_string(),
                "team": refs::team_json(&teams, r.team_id.as_deref()),
                "tasks_completed": json(&r.tasks_completed),
                "monthly_review": r.monthly_review,
                "task_remarks": json(&r.task_remarks),
                "blockers": r.blockers,
                "leave_days": leave.get(&r.id).copied().unwrap_or(0),
                "suggestions": r.suggestions,
                "status": r.status,
                "review_note": r.review_note,
                "reviewed_by": refs::user_json(&users, r.reviewed_by.as_deref()),
                "reviewed_at": r.reviewed_at.map(drf_datetime),
                "created_at": drf_datetime(r.created_at),
                "updated_at": drf_datetime(r.updated_at),
            })
        })
        .collect())
}

/// One row as JSON.
///
/// # Errors
/// A failed query.
pub async fn render_one(pool: &MySqlPool, row: Row) -> sqlx::Result<Value> {
    Ok(render(pool, std::slice::from_ref(&row)).await?.pop().unwrap_or(Value::Null))
}

/// The caller's review for `(year, month)`, the first by id.
///
/// # Errors
/// A failed query.
pub async fn for_month(conn: &mut MySqlConnection, user_id: &str, year: i32, month: u32) -> sqlx::Result<Option<Row>> {
    let sql = format!("{SELECT} WHERE r.user_id = ? AND r.year = ? AND r.month = ? ORDER BY r.id LIMIT 1");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).bind(year).bind(month).fetch_optional(conn).await
}

/// `GET monthly-reviews/` and `GET monthly-reviews/history/`: newest month
/// first, searchable by status and team name.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let mut w = Where::default();
    w.and("r.user_id = ?", [Arg::Str(user.id().to_owned())])
        .search(&["r.status", "tm.name"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let select = format!("{SELECT} LEFT JOIN intern_teams tm ON tm.id = r.team_id");
    let list = List {
        count_from: "FROM intern_monthly_review r LEFT JOIN intern_teams tm ON tm.id = r.team_id",
        select: &select,
        sort: SortMap(&[
            ("year", &["r.year"]),
            ("month", &["r.month"]),
            ("status", &["r.status"]),
            ("created_at", &["r.created_at"]),
        ]),
        tiebreak: "r.id",
        default_order: "r.year DESC, r.month DESC, r.id",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data = render(&st.core.pool, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET monthly-reviews/{id}/`.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let sql = format!("{SELECT} WHERE r.id = ? AND r.user_id = ?");
    let row: Option<Row> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&id).bind(user.id()).fetch_optional(&st.core.pool).await?;
    let row = row.ok_or_else(|| ApiError::bad("Monthly review not found."))?;
    Ok(ok(&render_one(&st.core.pool, row).await?))
}

/// `GET monthly-reviews/current/`: the open window's review, or the last
/// closed window's when none is open.
pub async fn current(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let mut w = window::current(st.ist_today());
    if !w.is_open {
        let (y, m) = window::previous(w.year, w.month);
        w = window::for_month(y, m);
    }
    let row = for_month(&mut *st.core.pool.acquire().await?, user.id(), w.year, w.month).await?;
    let review = match row {
        Some(row) => render_one(&st.core.pool, row).await?,
        None => Value::Null,
    };
    Ok(ok(&json!({"window": w.json(), "review": review})))
}

/// One task of a month, as a snapshot.
#[derive(sqlx::FromRow)]
pub struct MonthTask {
    id: String,
    title: String,
    category: String,
    complexity: String,
    deadline: NaiveDate,
    status: String,
    output_link: Option<String>,
    team_id: Option<String>,
}

/// `month_tasks`: the intern's tasks due in the window's month, from every
/// team, as `task_snapshot`s (`status_key` names the status), soonest first.
///
/// # Errors
/// A failed query.
pub async fn month_tasks(
    pool: &MySqlPool,
    user_id: &str,
    w: &Window,
    completed_only: bool,
    status_key: &str,
) -> sqlx::Result<Vec<Value>> {
    let only = if completed_only { " AND status IN ('COMPLETED', 'WAITING_FOR_REVIEW')" } else { "" };
    let sql = format!(
        "SELECT id, title, category, complexity, deadline, status, output_link, team_id FROM intern_task \
         WHERE assigned_to = ? AND deadline BETWEEN ? AND ? AND is_archived = 0{only} ORDER BY deadline, id"
    );
    let tasks: Vec<MonthTask> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(w.period_start)
        .bind(w.period_end)
        .fetch_all(pool)
        .await?;
    let teams = refs::teams(pool, &tasks.iter().filter_map(|t| t.team_id.as_deref()).collect::<Vec<_>>()).await?;
    Ok(tasks
        .into_iter()
        .map(|t| {
            let mut v = serde_json::Map::new();
            v.insert("task_id".into(), json!(t.id));
            v.insert("title".into(), json!(t.title));
            v.insert("category".into(), json!(t.category));
            v.insert("complexity".into(), json!(t.complexity));
            v.insert("deadline".into(), json!(t.deadline.to_string()));
            v.insert(status_key.into(), json!(t.status));
            v.insert("output_link".into(), json!(t.output_link));
            v.insert("team".into(), refs::team_json(&teams, t.team_id.as_deref()));
            Value::Object(v)
        })
        .collect())
}

/// `GET monthly-reviews/prefill/`: the window, the month's tasks, the
/// caller's review for it and their leave days so far. No membership check,
/// as on Django (W4-INT-26).
pub async fn prefill(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let today = st.ist_today();
    let w = window::current(today);
    let existing: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT id, status, review_note FROM intern_monthly_review WHERE user_id = ? AND year = ? AND month = ? \
         ORDER BY id LIMIT 1",
    )
    .bind(user.id())
    .bind(w.year)
    .bind(w.month)
    .fetch_optional(&st.core.pool)
    .await?;
    let existing =
        existing.map_or(Value::Null, |(id, status, note)| json!({"id": id, "status": status, "review_note": note}));
    let leave = leave_days_between(&st.core.pool, user.id(), w.period_start, today.min(w.period_end)).await?;
    let tasks = month_tasks(&st.core.pool, user.id(), &w, false, "status").await?;
    let mut body = w.json();
    if let Value::Object(map) = &mut body {
        map.insert("existing_review".into(), existing);
        map.insert("leave_days".into(), json!(leave));
        map.insert("tasks".into(), Value::Array(tasks));
    }
    Ok(ok(&body))
}
