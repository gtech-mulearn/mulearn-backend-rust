//! `GET public/list-ig-top100/` (`common_views.py::ListTopIgUsersAPI`): the
//! 100 users with the most approved karma from tasks of the interest groups
//! named by `ig_name` (repeatable; matched as the column's collation
//! matches), as `[{userid, muid, full_name, ig_karma, igs}]`. No `ig_name`
//! is an empty list.
//!
//! Django ran this (1.2 s on the bench database) on every request. Each set
//! of names is cached for 60 seconds, at most 256 sets at a time.

use std::sync::Arc;

use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::query_all;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::current_igs;
use crate::SiteState;
use platform::sql::marks;

/// The cache key: the names, sorted, without repeats (`IN` ignores both).
///
/// ```
/// use site::boards::ig_top::key;
/// assert_eq!(key(Some("ig_name=Web&ig_name=AI&ig_name=Web")), vec!["AI", "Web"]);
/// assert!(key(None).is_empty());
/// ```
pub fn key(raw: Option<&str>) -> Vec<String> {
    let mut names = query_all(raw, "ig_name");
    names.sort();
    names.dedup();
    names
}

async fn build(pool: MySqlPool, names: Vec<String>) -> Result<Bytes, ApiError> {
    if names.is_empty() {
        return envelope::success_bytes(&Vec::<Value>::new()).map_err(ApiError::internal);
    }
    let sql = format!(
        "SELECT k.user_id, u.muid, u.full_name, CAST(SUM(k.karma) AS SIGNED) AS ig_karma
         FROM karma_activity_log k
         JOIN task_list t ON t.id = k.task_id
         JOIN interest_group ig ON ig.id = t.ig_id
         JOIN `user` u ON u.id = k.user_id
         WHERE ig.name IN ({}) AND k.appraiser_approved = 1
         GROUP BY k.user_id, u.muid, u.full_name
         ORDER BY ig_karma DESC, k.user_id LIMIT 100",
        marks(names.len())
    );
    let mut q = sqlx::query_as::<_, (String, String, String, i64)>(sqlx::AssertSqlSafe(sql));
    for n in &names {
        q = q.bind(n);
    }
    let users = q.fetch_all(&pool).await?;
    let ids: Vec<String> = users.iter().map(|u| u.0.clone()).collect();
    let igs = current_igs(&pool, &ids).await?;
    let rows: Vec<Value> = users
        .into_iter()
        .map(|(userid, muid, full_name, ig_karma)| {
            let groups = igs.get(&userid).cloned().unwrap_or_default();
            json!({ "userid": userid, "muid": muid, "full_name": full_name, "ig_karma": ig_karma, "igs": groups })
        })
        .collect();
    envelope::success_bytes(&rows).map_err(ApiError::internal)
}

/// `GET public/list-ig-top100/`.
pub async fn list(State(st): State<SiteState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let names = key(raw.as_deref());
    let pool = st.core.pool.clone();
    let bytes = st
        .ig_top100
        .try_get_with(names.clone(), async move { build(pool, names).await })
        .await
        .map_err(|e: Arc<ApiError>| ApiError::internal(anyhow::anyhow!("ig top-100: {e}")))?;
    Ok(envelope::json_bytes(StatusCode::OK, bytes))
}
