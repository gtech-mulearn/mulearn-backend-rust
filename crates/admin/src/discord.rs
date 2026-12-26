//! Discord moderation pages (Django `api/dashboard/discord_moderator/`,
//! `discord_mod_views.py`): `TaskList`, `PendingTasks` and `LeaderBoard`
//! over the karma activity log.
//!
//! The task list is always in id order and ignores `sortBy` (W5-DMO-2).
//! `pendingcounts/?date=` counts the rows created on that UTC day and
//! refuses a date it cannot read (W5-DMO-1). The leaderboard groups by the
//! approver's account, not their name, and ignores `search` (W5-DMO-3,
//! W5-DMO-4).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Days, NaiveDate};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::form::date_field;
use platform::paged::{List, respond};
use platform::pagination::{PageQuery, SortMap, page_window, query_last};
use platform::permission::Permission;
use platform::sql::Where;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;

use crate::AdminState;

/// The serializer's `get_status`.
///
/// ```
/// use admin::discord::status;
/// assert_eq!(status(Some(true), Some(true)), "Karma Awarded");
/// assert_eq!(status(Some(true), None), "Peer Approved");
/// assert_eq!(status(Some(false), Some(true)), "Appraiser Approved");
/// assert_eq!(status(None, Some(false)), "Pending");
/// ```
pub fn status(peer: Option<bool>, appraiser: Option<bool>) -> &'static str {
    match (peer == Some(true), appraiser == Some(true)) {
        (true, true) => "Karma Awarded",
        (true, false) => "Peer Approved",
        (false, true) => "Appraiser Approved",
        (false, false) => "Pending",
    }
}

/// The joins the task list's rows (and its search) read.
const JOINED: &str = "FROM karma_activity_log k JOIN `user` u ON u.id = k.user_id JOIN task_list t ON t.id = k.task_id";

/// One task list row.
#[derive(sqlx::FromRow)]
struct Task {
    id: String,
    full_name: String,
    title: String,
    discord_link: Option<String>,
    peer_approved: Option<bool>,
    appraiser_approved: Option<bool>,
}

/// `GET tasklist/`: the karma activity log, paged, searchable by id,
/// learner name, task title and task link.
pub async fn tasks(State(st): State<AdminState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::DiscordModerate).await?;
    let raw = raw.as_deref();
    let search = PageQuery::parse(raw).search;
    let mut filter = Where::default();
    filter.search(&["k.id", "u.full_name", "t.title", "t.discord_link"], search.as_deref());
    let list = List {
        // The joins follow foreign keys on NOT NULL columns, so the count
        // needs them only to search.
        count_from: if search.is_some() { JOINED } else { "FROM karma_activity_log k" },
        select: concat!(
            "SELECT k.id, u.full_name, t.title, t.discord_link, k.peer_approved, k.appraiser_approved ",
            "FROM karma_activity_log k JOIN `user` u ON u.id = k.user_id JOIN task_list t ON t.id = k.task_id"
        ),
        sort: SortMap(&[]),
        tiebreak: "k.id",
        default_order: "k.id ASC",
    };
    let page = list.fetch::<Task>(&st.core.pool, raw, &filter.sql(), filter.args()).await?;
    let data: Vec<Value> = page
        .rows
        .into_iter()
        .map(|t| {
            json!({
                "id": t.id,
                "full_name": t.full_name,
                "task_name": t.title,
                "status": status(t.peer_approved, t.appraiser_approved),
                "discordlink": t.discord_link,
            })
        })
        .collect();
    Ok(respond(&data, &page.pagination))
}

/// The UTC day `?date=` names: `None` without one, else its day or the DRF
/// date error.
///
/// ```
/// use admin::discord::day;
/// assert_eq!(day(None), Ok(None));
/// assert_eq!(day(Some("")), Ok(None));
/// assert_eq!(day(Some("2026-12-20")).unwrap().unwrap().to_string(), "2026-12-20");
/// assert!(day(Some("20-12-2026")).unwrap_err().starts_with("Date has wrong format."));
/// ```
///
/// # Errors
/// A date that is not `YYYY-MM-DD`.
pub fn day(raw: Option<&str>) -> Result<Option<NaiveDate>, String> {
    match raw.filter(|d| !d.is_empty()) {
        None => Ok(None),
        Some(d) => date_field(&Value::String(d.to_owned())),
    }
}

/// `GET pendingcounts/`: rows not yet approved by a peer, and by an
/// appraiser (`NULL` is not counted), on one day or overall.
pub async fn pending(State(st): State<AdminState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    const COUNTS: &str = "SELECT COUNT(CASE WHEN k.peer_approved = 0 THEN 1 END), \
                          COUNT(CASE WHEN k.appraiser_approved = 0 THEN 1 END) FROM karma_activity_log k";
    st.core.permissions.require(&user, Permission::DiscordModerate).await?;
    let date = day(query_last(raw.as_deref(), "date").as_deref()).map_err(ApiError::bad)?;
    let (peer, appraise): (i64, i64) = match date {
        None => sqlx::query_as(COUNTS).fetch_one(&st.core.pool).await?,
        Some(d) => {
            let start = d.and_time(chrono::NaiveTime::MIN);
            let end = start.checked_add_days(Days::new(1)).unwrap_or(start);
            let sql = format!("{COUNTS} WHERE k.created_at >= ? AND k.created_at < ?");
            sqlx::query_as(AssertSqlSafe(sql)).bind(start).bind(end).fetch_one(&st.core.pool).await?
        }
    };
    Ok(ok(&json!({"peer_pending": peer, "appraise_pending": appraise})))
}

/// The approver column `?option=` names (`peer` when missing).
///
/// ```
/// use admin::discord::approver_column;
/// assert_eq!(approver_column(None), Some("peer_approved_by"));
/// assert_eq!(approver_column(Some("appraiser")), Some("appraiser_approved_by"));
/// assert_eq!(approver_column(Some("")), None);
/// assert_eq!(approver_column(Some("Peer")), None);
/// ```
pub fn approver_column(option: Option<&str>) -> Option<&'static str> {
    match option.unwrap_or("peer") {
        "peer" => Some("peer_approved_by"),
        "appraiser" => Some("appraiser_approved_by"),
        _ => None,
    }
}

/// `GET leaderboard/`: approvals per approver, most first, paged.
pub async fn leaderboard(State(st): State<AdminState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::DiscordModerate).await?;
    let raw = raw.as_deref();
    let col = approver_column(query_last(raw, "option").as_deref())
        .ok_or_else(|| ApiError::bad("option must be 'peer' or 'appraiser'"))?;
    let from = format!(
        "FROM karma_activity_log k JOIN `user` u ON u.id = k.{col} WHERE k.{col} IS NOT NULL AND k.{col} <> ''"
    );
    let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!("SELECT COUNT(DISTINCT k.{col}) {from}")))
        .fetch_one(&st.core.pool)
        .await?;
    let (range, pagination) = page_window(usize::try_from(count).unwrap_or(0), &PageQuery::parse(raw));
    let mut data: Vec<Value> = Vec::new();
    if !range.is_empty() {
        let sql = format!(
            "SELECT MIN(u.full_name) AS name, COUNT(*) AS `count`, MIN(u.muid) AS muid {from} \
             GROUP BY k.{col} ORDER BY `count` DESC, name, muid, k.{col} LIMIT ? OFFSET ?"
        );
        let rows: Vec<(String, i64, String)> = sqlx::query_as(AssertSqlSafe(sql))
            .bind(range.len() as u64)
            .bind(range.start as u64)
            .fetch_all(&st.core.pool)
            .await?;
        data =
            rows.into_iter().map(|(name, count, muid)| json!({"name": name, "count": count, "muid": muid})).collect();
    }
    Ok(respond(&data, &pagination))
}
