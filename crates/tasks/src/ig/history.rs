//! `GET dashboard/ig/tasks/{id}/history/`: a task's history rows, newest
//! first.
//!
//! Open to Admins, and for IG-lead tasks to the cluster's leads and the
//! group's leads (verified, active, unrevoked links: W2-TSK-23). Deleted
//! tasks keep their history. Filters: `action_type`, `actor_id`,
//! `date_from` and `date_to` (a date covers the whole day, UTC).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::dateparse::{parse_date, parse_datetime};
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::Value;

use super::NOT_FOUND;
use crate::TasksState;
use crate::access::TaskRoles;
use crate::row::{Scope, load};

const FROM: &str = "FROM system_action_log a LEFT JOIN user u ON u.id = a.actor_user_id";
const SELECT: &str = "SELECT a.id, a.action_type, a.actor_user_id, u.full_name AS actor_name,
    CAST(a.old_data AS CHAR) AS old_data, CAST(a.new_data AS CHAR) AS new_data, a.remarks, a.created_at";
const SEARCHED: [&str; 3] = ["a.action_type", "a.remarks", "u.full_name"];

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    action_type: String,
    actor_user_id: Option<String>,
    actor_name: Option<String>,
    old_data: Option<String>,
    new_data: Option<String>,
    remarks: Option<String>,
    created_at: NaiveDateTime,
}

#[derive(Serialize)]
struct Actor<'a> {
    id: &'a str,
    full_name: Option<&'a str>,
}

/// A row as `IGTaskAuditLogSerializer` writes it.
#[derive(Serialize)]
struct Item<'a> {
    id: &'a str,
    action_type: &'a str,
    actor: Option<Actor<'a>>,
    old_data: Value,
    new_data: Value,
    remarks: Option<&'a str>,
    created_at: String,
}

fn json_of(text: Option<&str>) -> Value {
    text.and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null)
}

impl<'a> From<&'a Row> for Item<'a> {
    fn from(r: &'a Row) -> Self {
        Self {
            id: &r.id,
            action_type: &r.action_type,
            actor: r.actor_user_id.as_deref().map(|id| Actor { id, full_name: r.actor_name.as_deref() }),
            old_data: json_of(r.old_data.as_deref()),
            new_data: json_of(r.new_data.as_deref()),
            remarks: r.remarks.as_deref(),
            created_at: drf_datetime(r.created_at),
        }
    }
}

/// Django's `_parse_filter_dt`: a date is its first or last instant (UTC),
/// anything else a datetime.
fn bound(text: &str, end: bool) -> Option<NaiveDateTime> {
    let cleaned = platform::py::strip(text);
    if let Some(d) = parse_date(cleaned) {
        return Some(platform::dateparse::day_bound(d, end));
    }
    parse_datetime(cleaned)
}

/// The filters on task `id`'s rows.
fn filters(id: &str, raw: Option<&str>) -> Result<Where, ApiError> {
    let param = |key: &str| query_last(raw, key).filter(|v| !v.is_empty());
    let mut w = Where::default();
    w.and("a.entity_name = 'task_list' AND a.entity_id = ?", [Arg::Str(id.to_owned())]);
    if let Some(action) = param("action_type") {
        w.and("a.action_type = ?", [Arg::Str(action)]);
    }
    if let Some(actor) = param("actor_id") {
        w.and("a.actor_user_id = ?", [Arg::Str(actor)]);
    }
    for (key, term, end) in [("date_from", "a.created_at >= ?", false), ("date_to", "a.created_at <= ?", true)] {
        if let Some(text) = param(key) {
            let at = bound(&text, end).ok_or_else(|| ApiError::bad(format!("Invalid {key} format. Use ISO-8601.")))?;
            w.and(term, [Arg::Time(at)]);
        }
    }
    w.search(&SEARCHED, PageQuery::parse(raw).search.as_deref());
    Ok(w)
}

/// `GET dashboard/ig/tasks/{id}/history/`.
pub async fn list(
    State(st): State<TasksState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    // The roles first and the connection let go before the page is read:
    // one request holds one connection at a time.
    let roles = TaskRoles::load(&st.core.permissions, user.id()).await?;
    let admin = st.core.permissions.everywhere(&user, Permission::TaskViewHistory).await?;
    let task = {
        let mut conn = st.core.pool.acquire().await?;
        let task =
            load(&mut conn, &id, Scope::Any, false).await?.ok_or_else(|| ApiError::NotFoundText(NOT_FOUND.into()))?;
        let may = admin || {
            let ig_lead = task.is_ig_lead_task(&mut conn).await?;
            ig_lead && (roles.reviews_cluster(task.ig_category.as_deref()) || roles.leads(task.ig_code.as_deref()))
        };
        if !may {
            return Err(ApiError::Forbidden("You do not have permission to view history for this task.".into()));
        }
        task
    };
    let w = filters(&task.id, raw.as_deref())?;
    let select = format!("{SELECT} {FROM}");
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SortMap(&[]),
        tiebreak: "a.id",
        default_order: "a.created_at DESC, a.id DESC",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let items: Vec<Item<'_>> = page.rows.iter().map(Item::from).collect();
    Ok(paged::respond(&items, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_widen_a_date_to_its_day() {
        let start = bound(" 2026-08-14 ", false).map(|t| t.to_string());
        let end = bound("2026-08-14", true).map(|t| t.to_string());
        assert_eq!(start.as_deref(), Some("2026-08-14 00:00:00"));
        assert_eq!(end.as_deref(), Some("2026-08-14 23:59:59.999999"));
        assert_eq!(
            bound("2026-08-14T10:00:00+05:30", true).map(|t| t.to_string()).as_deref(),
            Some("2026-08-14 04:30:00")
        );
        assert_eq!(bound("2026-02-30", false), None);
        assert_eq!(bound("soon", false), None);
    }

    #[test]
    fn filters_refuse_bad_dates_and_keep_the_task() {
        let w = filters("t1", Some("action_type=TASK_REVIEW&actor_id=u1")).unwrap_or_default();
        assert_eq!(w.args()[..3], [Arg::Str("t1".into()), Arg::Str("TASK_REVIEW".into()), Arg::Str("u1".into())]);
        let Err(ApiError::BadRequest { message, .. }) = filters("t1", Some("date_to=nope")) else { panic!("400") };
        assert_eq!(message.general, [Value::from("Invalid date_to format. Use ISO-8601.")]);
        assert!(filters("t1", Some("date_from=2026-08-14")).is_ok());
    }

    #[test]
    fn rows_read_their_json() {
        assert_eq!(json_of(Some("{\"a\": 1}")), serde_json::json!({"a": 1}));
        assert_eq!(json_of(None), Value::Null);
    }
}
