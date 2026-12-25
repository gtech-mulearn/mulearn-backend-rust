//! `GET dashboard/task/csv/` (Django's `TaskListCSV`): the live, active
//! tasks as the staff list shows them ([`crate::staff::list`]: its search
//! and `sortBy`), every row, sent as the gzip-encoded `Task List.csv`
//! ([`platform::csv_export`]), one column per `TaskListSerializer` field;
//! skills are written as Python writes a list of dicts.
//!
//! More than [`MAX_ROWS`] matching tasks answer Django's 400 instead of a
//! cut file. Without `sortBy` the rows are in id order (W2-TSK-31: Django's
//! had no order).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::csv_export::{self, Page, Ready, cell};
use platform::envelope::{ApiError, ApiResult};
use platform::paged::List;
use platform::pagination::PageQuery;
use platform::permission::Permission;
use platform::sql::Where;
use serde_json::Value;

use crate::TasksState;
use crate::staff::list::{FROM, Row, SEARCHED, SELECT, SORT, extras, item};

/// The most rows one export holds (Django's `MAX_CSV_EXPORT_ROWS`).
pub const MAX_ROWS: i64 = 10_000;
/// The download's name (Django's).
pub const NAME: &str = "Task List";
/// The columns, in `TaskListSerializer`'s order.
pub const HEADER: [&str; 23] = [
    "id",
    "hashtag",
    "title",
    "description",
    "karma",
    "total_karma_gainers",
    "channel",
    "type",
    "active",
    "variable_karma",
    "usage_count",
    "level",
    "org",
    "ig",
    "event",
    "event_id",
    "updated_at",
    "updated_by",
    "created_by",
    "created_at",
    "bonus_time",
    "bonus_karma",
    "skills",
];

/// Django's refusal of an export of `count` rows, over [`MAX_ROWS`].
///
/// ```
/// use tasks::sheets::export::too_many;
/// assert!(too_many(10_001).unwrap().starts_with("This export has 10001 rows, over the 10000-row CSV limit."));
/// assert_eq!(too_many(10_000), None);
/// ```
#[must_use]
pub fn too_many(count: i64) -> Option<String> {
    (count > MAX_ROWS).then(|| format!(
        "This export has {count} rows, over the {MAX_ROWS}-row CSV limit. Narrow your search/filter, or contact the backend team about a bulk export."
    ))
}

/// The cells of serialized rows, in [`HEADER`] order.
///
/// ```
/// let page = tasks::sheets::export::cells(&[serde_json::json!({"id": "t", "active": true, "skills": []})]);
/// assert_eq!((page[0][0].as_str(), page[0][8].as_str(), page[0][22].as_str(), page[0][1].as_str()), ("t", "True", "[]", ""));
/// ```
pub fn cells(items: &[Value]) -> Page {
    items.iter().map(|v| HEADER.iter().map(|h| cell(&v[*h])).collect()).collect()
}

/// `GET csv/`.
pub async fn csv(State(st): State<TasksState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::TaskManage).await?;
    let raw = raw.as_deref();
    let mut w = Where::default();
    w.and("t.is_deleted = 0", []);
    w.and("t.active = 1", []);
    w.search(&SEARCHED, PageQuery::parse(raw).search.as_deref());
    let pool = &st.core.pool;
    let sql = format!("SELECT COUNT(*) {FROM} WHERE {}", w.sql());
    let count: i64 =
        platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), w.args()).fetch_one(pool).await?;
    if let Some(text) = too_many(count) {
        return Err(ApiError::bad(text));
    }
    let list = List { count_from: FROM, select: "", sort: SORT, tiebreak: "t.id", default_order: "t.id ASC" };
    let sql = format!("{SELECT} {FROM} WHERE {} ORDER BY {} LIMIT {MAX_ROWS}", w.sql(), list.order(raw));
    let rows: Vec<Row> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_all(pool).await?;
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let (counts, linked) = extras(&st, &ids).await?;
    let items = rows
        .iter()
        .map(|r| serde_json::to_value(item(r, &counts, &linked)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(ApiError::internal)?;
    Ok(csv_export::download(NAME, &HEADER, Ready(Some(cells(&items)))))
}
