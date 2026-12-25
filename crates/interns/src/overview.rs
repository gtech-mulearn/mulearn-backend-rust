//! The intern's overview (Django `overview/overview_views.py`
//! `InternOverviewStatusAPI`, `InternOverviewActivityAPI`,
//! `InternOverviewLeaderboardTopAPI`).
//!
//! The status numbers follow F-Q8 (W4-INT-18): `total_interns` counts the
//! caller's team, `join_date` is the membership's own, and
//! `completed_tasks` counts verified tasks of the current team.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::member::{self, HOLDS_MEMBER_ROLE};
use crate::{InternsState, access, board, refs};

/// `GET overview/status/`.
pub async fn status(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let link = member::current(&mut *st.core.pool.acquire().await?, me)
        .await?
        .ok_or_else(|| ApiError::bad("Not an intern."))?;
    let sql = format!(
        "SELECT CAST(COALESCE((SELECT SUM(karma) FROM intern_karma_activity_log WHERE user_id = ?), 0) AS SIGNED), \
         (SELECT COUNT(*) FROM intern_task WHERE assigned_to = ? AND team_id = ? AND is_verified = 1), \
         (SELECT COUNT(*) FROM user_intern_team_link m WHERE m.team_id = ? AND m.is_current = 1 AND {HOLDS_MEMBER_ROLE})"
    );
    let (karma, completed, total): (i64, i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(me)
        .bind(me)
        .bind(&link.team_id)
        .bind(&link.team_id)
        .fetch_one(&st.core.pool)
        .await?;
    let teams = refs::teams(&st.core.pool, &[&link.team_id]).await?;
    let team = teams.get(&link.team_id);
    Ok(ok(&json!({
        "team": team.map(|t| json!({"id": t.id, "name": t.name, "code": t.code})),
        "guild": team.map(|t| t.name.clone()),
        "status": link.intern_status,
        "join_date": link.join_date.to_string(),
        "total_intern_karma": karma,
        "completed_tasks": completed,
        "total_interns": total,
    })))
}

/// The activity title of a row with no task still assigned to the caller
/// (`ACTIVITY_TITLES`, else the hashtag).
///
/// ```
/// use interns::overview::fallback_title;
/// assert_eq!(fallback_title("DAILY_LOG", "#intern-daily-log"), "Daily timesheet submitted");
/// assert_eq!(fallback_title("MONTHLY_REVIEW", "#x"), "Monthly review approved");
/// assert_eq!(fallback_title("TASK_VERIFIED", "#x"), "Task verified");
/// assert_eq!(fallback_title("OTHER", "#x"), "#x");
/// ```
pub fn fallback_title<'a>(source: &str, hashtag: &'a str) -> &'a str {
    match source {
        "DAILY_LOG" => "Daily timesheet submitted",
        "MONTHLY_REVIEW" => "Monthly review approved",
        "TASK_VERIFIED" => "Task verified",
        _ => hashtag,
    }
}

/// One karma activity row.
#[derive(Debug, sqlx::FromRow)]
struct Activity {
    id: String,
    hashtag: String,
    source: String,
    karma: i32,
    created_at: NaiveDateTime,
    task_title: Option<String>,
    task_assignee: Option<String>,
}

impl Activity {
    fn json(&self, me: &str) -> Value {
        let title = match (&self.task_title, &self.task_assignee) {
            (Some(title), Some(to)) if to == me => title.as_str(),
            _ => fallback_title(&self.source, &self.hashtag),
        };
        json!({
            "id": self.id,
            "task_title": title,
            "hashtag": self.hashtag,
            "source": self.source,
            "karma": self.karma,
            "created_at": drf_datetime(self.created_at),
        })
    }
}

const ACTIVITY_FROM: &str = "FROM intern_karma_activity_log k LEFT JOIN intern_task tk ON tk.id = k.task_id";

/// `GET overview/activity/`: the caller's karma rows, newest first,
/// searchable by hashtag and task title.
pub async fn activity(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let mut w = Where::default();
    w.and("k.user_id = ?", [Arg::Str(me.to_owned())]);
    w.search(&["k.hashtag", "tk.title"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let select = format!(
        "SELECT k.id, k.hashtag, k.source, k.karma, k.created_at, tk.title AS task_title, tk.assigned_to AS task_assignee \
         {ACTIVITY_FROM}"
    );
    let list = List {
        count_from: ACTIVITY_FROM,
        select: &select,
        sort: SortMap(&[("created_at", &["k.created_at"])]),
        tiebreak: "k.id",
        default_order: "k.created_at DESC, k.id",
    };
    let page = list.fetch::<Activity>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(|a| a.json(me)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET overview/leaderboard/top/`: the first three of the leaderboard.
pub async fn top(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let rows = board::page(&st.core.pool, st.ist_today(), 0, 3).await?;
    Ok(ok(&rows.iter().map(board::Ranked::top_json).collect::<Vec<_>>()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(task: Option<(&str, &str)>) -> Activity {
        Activity {
            id: "k".into(),
            hashtag: "#intern-bkn-login".into(),
            source: "TASK_VERIFIED".into(),
            karma: 10,
            created_at: chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(4, 5, 6).unwrap(),
            task_title: task.map(|t| t.0.to_owned()),
            task_assignee: task.map(|t| t.1.to_owned()),
        }
    }

    #[test]
    fn a_task_title_shows_only_while_the_task_is_still_the_callers() {
        assert_eq!(row(Some(("Login", "me"))).json("me")["task_title"], "Login");
        assert_eq!(row(Some(("Login", "other"))).json("me")["task_title"], "Task verified");
        assert_eq!(row(None).json("me")["task_title"], "Task verified");
        let keys: Vec<String> = row(None).json("me").as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["id", "task_title", "hashtag", "source", "karma", "created_at"]);
        assert_eq!(row(None).json("me")["created_at"], "2026-12-01T04:05:06Z");
    }
}
