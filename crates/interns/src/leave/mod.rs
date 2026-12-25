//! The intern's leave (Django `leave/leave_views.py`
//! `InternLeaveRequestAPI`, `InternLeaveHistoryAPI`,
//! `InternLeaveBalanceAPI`; `leave/serializers.py`
//! `InternLeaveHistorySerializer`). The request itself is [`write`].

pub mod write;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::form::Body;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use crate::model::{CANCELLED, PENDING};
use crate::{InternsState, access, refs};

/// The balance's leave types, in Django's key order.
pub const BALANCE_TYPES: [&str; 4] = ["SICK", "CASUAL", "WFH", "EMERGENCY"];

const SELECT: &str = "SELECT l.id, l.leave_type, l.start_date, l.end_date, l.reason, l.team_id, l.status, l.review_note, \
     l.reviewed_by, l.reviewed_at, l.created_at FROM intern_leave_request l";

/// One leave request as `InternLeaveHistorySerializer` shows it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct LeaveRow {
    id: String,
    leave_type: String,
    start_date: NaiveDate,
    end_date: NaiveDate,
    reason: String,
    team_id: Option<String>,
    status: String,
    review_note: Option<String>,
    reviewed_by: Option<String>,
    reviewed_at: Option<NaiveDateTime>,
    created_at: NaiveDateTime,
}

/// The rows as JSON, their teams and reviewers loaded in one query each.
async fn render(pool: &MySqlPool, rows: &[LeaveRow]) -> sqlx::Result<Vec<Value>> {
    let team_ids: Vec<&str> = rows.iter().filter_map(|l| l.team_id.as_deref()).collect();
    let user_ids: Vec<&str> = rows.iter().filter_map(|l| l.reviewed_by.as_deref()).collect();
    let (teams, users) = tokio::try_join!(refs::teams(pool, &team_ids), refs::users(pool, &user_ids))?;
    Ok(rows
        .iter()
        .map(|l| {
            json!({
                "id": l.id,
                "leave_type": l.leave_type,
                "start_date": l.start_date.to_string(),
                "end_date": l.end_date.to_string(),
                "reason": l.reason,
                "team": refs::team_json(&teams, l.team_id.as_deref()),
                "status": l.status,
                "review_note": l.review_note,
                "reviewed_by": refs::user_json(&users, l.reviewed_by.as_deref()),
                "reviewed_at": l.reviewed_at.map(drf_datetime),
                "created_at": drf_datetime(l.created_at),
            })
        })
        .collect())
}

/// `GET leave/` and `GET leave/history/`: the caller's requests, newest
/// first, searchable by type and status.
pub async fn list(State(st): State<InternsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let mut w = Where::default();
    w.and("l.user_id = ?", [Arg::Str(user.id().to_owned())]);
    w.search(&["l.leave_type", "l.status"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let list = List {
        count_from: "FROM intern_leave_request l",
        select: SELECT,
        sort: SortMap(&[("created_at", &["l.created_at"]), ("status", &["l.status"])]),
        tiebreak: "l.id",
        default_order: "l.created_at DESC, l.id",
    };
    let page = list.fetch::<LeaveRow>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data = render(&st.core.pool, &page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET leave/{id}/` and `GET leave/{id}/cancel/`: one of the caller's
/// requests.
pub async fn one(State(st): State<InternsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let sql = format!("{SELECT} WHERE l.id = ? AND l.user_id = ?");
    let leave: LeaveRow = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(&id)
        .bind(user.id())
        .fetch_optional(&st.core.pool)
        .await?
        .ok_or_else(|| ApiError::bad("Leave request not found."))?;
    let mut data = render(&st.core.pool, std::slice::from_ref(&leave)).await?;
    Ok(ok(&data.pop().unwrap_or(Value::Null)))
}

/// `PATCH leave/{id}/` and `PATCH leave/{id}/cancel/` with
/// `{"action": "cancel"}`: the caller cancels a pending request.
pub async fn cancel(
    State(st): State<InternsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let gone = || ApiError::bad("Pending leave request not found.");
    let pending: Option<String> =
        sqlx::query_scalar("SELECT id FROM intern_leave_request WHERE id = ? AND user_id = ? AND status = ?")
            .bind(&id)
            .bind(user.id())
            .bind(PENDING)
            .fetch_optional(&st.core.pool)
            .await?;
    pending.ok_or_else(gone)?;
    let body = Body::parse_object(&headers, &bytes)?;
    if body.get("action").and_then(Value::as_str) != Some("cancel") {
        return Err(ApiError::bad("Invalid action."));
    }
    let done = sqlx::query(
        "UPDATE intern_leave_request SET status = ?, updated_at = ? WHERE id = ? AND user_id = ? AND status = ?",
    )
    .bind(CANCELLED)
    .bind(st.now())
    .bind(&id)
    .bind(user.id())
    .bind(PENDING)
    .execute(&st.core.pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(gone());
    }
    Ok(ok_message("Leave request cancelled."))
}

/// `GET leave/balance/`: approved leave days used, per type (one
/// conditional sum per type, compared in the column's collation as
/// Django's filter does).
pub async fn balance(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let sums: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT CAST(COALESCE(SUM(CASE WHEN leave_type = 'SICK' THEN duration_days END), 0) AS SIGNED), \
         CAST(COALESCE(SUM(CASE WHEN leave_type = 'CASUAL' THEN duration_days END), 0) AS SIGNED), \
         CAST(COALESCE(SUM(CASE WHEN leave_type = 'WFH' THEN duration_days END), 0) AS SIGNED), \
         CAST(COALESCE(SUM(CASE WHEN leave_type = 'EMERGENCY' THEN duration_days END), 0) AS SIGNED) \
         FROM intern_leave_request WHERE user_id = ? AND status = 'APPROVED'",
    )
    .bind(user.id())
    .fetch_one(&st.core.pool)
    .await?;
    Ok(ok(&balance_json([sums.0, sums.1, sums.2, sums.3])))
}

/// The balance object from the used days of [`BALANCE_TYPES`], in order.
///
/// ```
/// let b = interns::leave::balance_json([0, 1, 3, 0]);
/// assert_eq!(b, serde_json::json!({"SICK": {"used": 0}, "CASUAL": {"used": 1}, "WFH": {"used": 3}, "EMERGENCY": {"used": 0}}));
/// let keys: Vec<String> = b.as_object().unwrap().keys().cloned().collect();
/// assert_eq!(keys, ["SICK", "CASUAL", "WFH", "EMERGENCY"]);
/// ```
pub fn balance_json(used: [i64; 4]) -> Value {
    let map: Map<String, Value> =
        BALANCE_TYPES.iter().zip(used).map(|(k, d)| ((*k).to_owned(), json!({"used": d}))).collect();
    Value::Object(map)
}
