//! The intern's daily timesheets (Django `timesheet/timesheet_views.py`
//! `InternTimesheetAPI`, `InternTimesheetPrefillAPI`,
//! `InternTimesheetTodayAPI`, `InternTimesheetHistoryAPI`).
//!
//! `GET timesheets/` and `GET timesheets/history/` are the same list.
//! `PATCH timesheets/` and `POST timesheets/{id}/` always failed on Django
//! and are not served (W4-INT-11).

pub mod form;
pub mod write;

use std::collections::HashMap;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::{Datelike, NaiveDate, NaiveDateTime, Weekday};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::json_text::JsonText;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::{MySqlConnection, MySqlPool};

use crate::member::{self, Link};
use crate::model::ON_LEAVE;
use crate::refs::{self, TeamRef, UserRef};
use crate::{InternsState, access};

/// `timesheet_id` matched no timesheet of the caller's.
pub const NOT_FOUND: &str = "Timesheet not found.";

/// The columns [`Row`] reads, through alias `t`.
pub const SELECT: &str = "SELECT t.id, t.user_id, t.team_id, t.entry_date, CAST(t.task AS CHAR) AS task, \
     t.description, CAST(t.hours AS CHAR) AS hours, t.blockers, t.end_of_day_note, t.edit_reason, t.review_note, \
     t.reviewed_by, t.reviewed_at, t.created_at FROM intern_daily_timesheet t";

/// One `intern_daily_timesheet` row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    /// The id.
    pub id: String,
    /// The intern.
    pub user_id: String,
    /// The team it was submitted in (null before teams).
    pub team_id: Option<String>,
    /// The day it is for.
    pub entry_date: NaiveDate,
    /// The task snapshot.
    pub task: Option<JsonText>,
    /// What the intern did.
    pub description: String,
    /// `hours`, as `"8.00"`.
    pub hours: String,
    /// Blockers.
    pub blockers: Option<String>,
    /// End-of-day note.
    pub end_of_day_note: Option<String>,
    /// Why it was last edited.
    pub edit_reason: Option<String>,
    /// A Lead's note.
    pub review_note: Option<String>,
    /// Who wrote the note.
    pub reviewed_by: Option<String>,
    /// When.
    pub reviewed_at: Option<NaiveDateTime>,
    /// Submitted at.
    pub created_at: NaiveDateTime,
}

impl Row {
    /// `InternTimesheetHistorySerializer`: `is_current_team` when it belongs
    /// to `link`'s stint (that team, from its join date on).
    pub fn json(
        &self,
        link: Option<&Link>,
        teams: &HashMap<String, TeamRef>,
        users: &HashMap<String, UserRef>,
    ) -> Value {
        let current =
            link.is_some_and(|l| self.team_id.as_deref() == Some(l.team_id.as_str()) && self.entry_date >= l.join_date);
        json!({
            "id": self.id,
            "entry_date": self.entry_date.to_string(),
            "task": self.task.as_ref().map_or(Value::Null, |t| t.0.clone()),
            "description": self.description,
            "hours": self.hours,
            "blockers": self.blockers,
            "end_of_day_note": self.end_of_day_note,
            "edit_reason": self.edit_reason,
            "review_note": self.review_note,
            "reviewed_by": refs::user_json(users, self.reviewed_by.as_deref()),
            "reviewed_at": self.reviewed_at.map(drf_datetime),
            "team": refs::team_json(teams, self.team_id.as_deref()),
            "is_current_team": current,
            "created_at": drf_datetime(self.created_at),
        })
    }
}

/// The rows as the history serializer shows them, teams and reviewers
/// loaded in one query each.
///
/// # Errors
/// A failed query.
pub async fn render(pool: &MySqlPool, rows: &[Row], link: Option<&Link>) -> sqlx::Result<Vec<Value>> {
    let team_ids: Vec<&str> = rows.iter().filter_map(|r| r.team_id.as_deref()).collect();
    let user_ids: Vec<&str> = rows.iter().filter_map(|r| r.reviewed_by.as_deref()).collect();
    let teams = refs::teams(pool, &team_ids).await?;
    let users = refs::users(pool, &user_ids).await?;
    Ok(rows.iter().map(|r| r.json(link, &teams, &users)).collect())
}

/// The caller's timesheet `id`.
///
/// # Errors
/// A failed query.
pub async fn own(conn: &mut MySqlConnection, user_id: &str, id: &str) -> sqlx::Result<Option<Row>> {
    let sql = format!("{SELECT} WHERE t.id = ? AND t.user_id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).bind(user_id).fetch_optional(conn).await
}

/// `_own_timesheets`: the filter for `?scope=` (`current`, the default: the
/// current stint; `previous`: everything else; `all`).
///
/// ```
/// use interns::timesheets::scope_filter;
/// let d = chrono::NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
/// assert_eq!(scope_filter(Some("scope=ALL"), "u", Some(("t", d))).unwrap().args().len(), 1);
/// assert!(scope_filter(Some("scope=previous"), "u", Some(("t", d))).unwrap().sql().contains("NOT (t.team_id <=> ?"));
/// assert!(scope_filter(None, "u", None).unwrap().sql().ends_with("FALSE"));
/// assert!(scope_filter(Some("scope=x"), "u", None).is_err());
/// ```
///
/// # Errors
/// Django's message for another scope.
pub fn scope_filter(raw: Option<&str>, user_id: &str, stint: Option<(&str, NaiveDate)>) -> Result<Where, ApiError> {
    let scope = query_last(raw, "scope").filter(|s| !s.is_empty()).unwrap_or_else(|| "current".into()).to_lowercase();
    let mut w = Where::default();
    w.and("t.user_id = ?", [Arg::Str(user_id.to_owned())]);
    let current = |w: &mut Where, negate: bool| match stint {
        Some((team, join)) => {
            let not = if negate { "NOT " } else { "" };
            w.and(
                format!("{not}(t.team_id <=> ? AND t.entry_date >= ?)"),
                [Arg::Str(team.to_owned()), Arg::Date(join)],
            );
        }
        None if !negate => {
            w.and("FALSE", []);
        }
        None => {}
    };
    match scope.as_str() {
        "current" => current(&mut w, false),
        "previous" => current(&mut w, true),
        "all" => {}
        _ => return Err(ApiError::bad("scope must be current, previous or all.")),
    }
    Ok(w)
}

/// `GET timesheets/` and `GET timesheets/history/`: the caller's timesheets
/// for `?scope=`, newest first, searchable by date.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let link = member::current(&mut *st.core.pool.acquire().await?, me).await?;
    let mut w = scope_filter(raw.as_deref(), me, link.as_ref().map(|l| (l.team_id.as_str(), l.join_date)))?;
    w.search(&["t.entry_date"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let list = List {
        count_from: "FROM intern_daily_timesheet t",
        select: SELECT,
        sort: SortMap(&[("entry_date", &["t.entry_date"])]),
        tiebreak: "t.id",
        default_order: "t.entry_date DESC, t.id",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data = render(&st.core.pool, &page.rows, link.as_ref()).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// One row shown alone (`is_current_team` from the current membership).
async fn single(st: &InternsState, row: Row) -> ApiResult<Response> {
    let link = member::current(&mut *st.core.pool.acquire().await?, &row.user_id).await?;
    let mut data = render(&st.core.pool, std::slice::from_ref(&row), link.as_ref()).await?;
    Ok(ok(&data.pop().unwrap_or(Value::Null)))
}

/// `GET timesheets/{id}/`.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let row =
        own(&mut *st.core.pool.acquire().await?, user.id(), &id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    single(&st, row).await
}

/// `GET timesheets/today/`: the caller's timesheet for today in India.
pub async fn today(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let sql = format!("{SELECT} WHERE t.user_id = ? AND t.entry_date = ? ORDER BY t.id LIMIT 1");
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(user.id())
        .bind(st.ist_today())
        .fetch_optional(&st.core.pool)
        .await?;
    single(&st, row.ok_or_else(|| ApiError::bad("No timesheet submitted for today."))?).await
}

/// The first and last day of ISO year `year` (Django's `__iso_year` bounds).
///
/// ```
/// let (a, b) = interns::timesheets::iso_year_bounds(2026);
/// assert_eq!((a.to_string(), b.to_string()), ("2025-12-29".into(), "2027-01-03".into()));
/// ```
pub fn iso_year_bounds(year: i32) -> (NaiveDate, NaiveDate) {
    let start = |y| NaiveDate::from_isoywd_opt(y, 1, Weekday::Mon).unwrap_or(NaiveDate::MIN);
    (start(year), start(year + 1).pred_opt().unwrap_or(NaiveDate::MAX))
}

/// One prefill task.
#[derive(sqlx::FromRow)]
struct Planned {
    id: String,
    title: String,
    category: String,
    deadline: NaiveDate,
    status: String,
    complexity: String,
    output_link: Option<String>,
}

/// `GET timesheets/prefill/`: this ISO week's open tasks of the caller's
/// current team (or of no team), for the submit form.
pub async fn prefill(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let today = st.ist_today();
    let link = member::current(&mut *st.core.pool.acquire().await?, user.id()).await?;
    if let Some(e) = member::working_error(link.as_ref(), today) {
        return Err(ApiError::bad(e));
    }
    let Some(link) = link else { return Err(ApiError::bad(crate::model::NOT_ACTIVE)) };
    if link.intern_status == ON_LEAVE {
        return Ok(ok(&json!({"tasks": [], "on_leave": true})));
    }
    let week = today.iso_week();
    let (first, last) = iso_year_bounds(week.year());
    let tasks: Vec<Planned> = sqlx::query_as(
        "SELECT id, title, category, deadline, status, complexity, output_link FROM intern_task \
         WHERE assigned_to = ? AND iso_week = ? AND deadline BETWEEN ? AND ? AND is_archived = 0 \
         AND (team_id = ? OR team_id IS NULL) AND NOT (status = 'COMPLETED' AND is_verified = 1) ORDER BY deadline, id",
    )
    .bind(user.id())
    .bind(week.week())
    .bind(first)
    .bind(last)
    .bind(&link.team_id)
    .fetch_all(&st.core.pool)
    .await?;
    let tasks: Vec<Value> = tasks
        .into_iter()
        .map(|t| {
            let overdue = t.status == "OVERDUE";
            json!({
                "task_id": t.id, "title": t.title, "category": t.category, "deadline": t.deadline.to_string(),
                "status": t.status, "complexity": t.complexity, "output_link": t.output_link, "is_overdue": overdue,
            })
        })
        .collect();
    Ok(ok(&json!({"tasks": tasks, "on_leave": false})))
}
