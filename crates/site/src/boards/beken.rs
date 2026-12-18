//! `GET public/leaderboard/top-100/` (`common_views.py::BekenAPI`): the 100
//! users with the most karma, Mentor and Enabler role holders (any link,
//! verified or not) and suspended users left out, as
//! `[{full_name, karma, interest_groups, organizations}]`. Cached 5 minutes.
//!
//! `karma` is the wallet's (`null` without one; those come last).
//! `organizations` are the titles of every organisation link.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use platform::envelope::{self, ApiError, ApiResult};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{current_igs, names_by_user};
use crate::SiteState;

async fn build(pool: MySqlPool) -> Result<Bytes, ApiError> {
    let users: Vec<(String, String, Option<i64>)> = sqlx::query_as(
        "SELECT u.id, u.full_name, w.karma FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id
         WHERE u.suspended_at IS NULL AND u.suspended_by IS NULL
           AND NOT EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id
                           WHERE l.user_id = u.id AND r.title IN ('Enabler', 'Mentor'))
         ORDER BY w.karma DESC, u.id LIMIT 100",
    )
    .fetch_all(&pool)
    .await?;
    let ids: Vec<String> = users.iter().map(|u| u.0.clone()).collect();
    let (mut igs, mut orgs) = tokio::try_join!(
        current_igs(&pool, &ids),
        names_by_user(
            &pool,
            "SELECT l.user_id, o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
             WHERE l.user_id IN ({}) ORDER BY l.id",
            &ids,
        ),
    )?;
    let rows: Vec<Value> = users
        .into_iter()
        .map(|(id, full_name, karma)| {
            json!({
                "full_name": full_name,
                "karma": karma,
                "interest_groups": igs.remove(&id).unwrap_or_default(),
                "organizations": orgs.remove(&id).unwrap_or_default(),
            })
        })
        .collect();
    envelope::success_bytes(&rows).map_err(ApiError::internal)
}

/// `GET public/leaderboard/top-100/`.
pub async fn top100(State(st): State<SiteState>) -> ApiResult<Response> {
    let pool = st.core.pool.clone();
    let bytes = st
        .top100
        .try_get_with((), async move { build(pool).await })
        .await
        .map_err(|e: Arc<ApiError>| ApiError::internal(anyhow::anyhow!("top-100: {e}")))?;
    Ok(envelope::json_bytes(StatusCode::OK, bytes))
}
