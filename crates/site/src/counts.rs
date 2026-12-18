//! `GET public/global-count/`: the landing page counters
//! (`common_views.py::GlobalCountAPI`, computed by `common_consumer.py::LandingStats`).
//!
//! | Key | Value |
//! |---|---|
//! | `members` | every user not suspended (`User.objects` is `ActiveUserManager`) |
//! | `org_type_counts` | `[{org_type, org_count}]` for College, Company and Community |
//! | `enablers_mentors_count` | `[{role__title, role_count}]`: Mentor and Enabler links, verified or not |
//! | `ig_count` | every interest group |
//! | `learning_circle_count` | every learning circle |
//!
//! Built once per 5 minutes, all five counts together, the waiting requests
//! sharing one build (Django's `CACHE_TTL`). Django also refreshes a part
//! when its model is saved through the ORM; Rust's copy can lag that by up
//! to 5 minutes, the lag Django already accepts for the websocket's karma
//! count. The two lists are sorted by their key, where Django's order was the
//! database's (W1-B37).

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use platform::envelope::{self, ApiError, ApiResult};
use serde::Serialize;
use sqlx::MySqlPool;

use crate::SiteState;

#[derive(Debug, Serialize, sqlx::FromRow)]
struct OrgCount {
    org_type: String,
    org_count: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct RoleCount {
    /// Django's `values("role__title")` key.
    #[serde(rename = "role__title")]
    #[sqlx(rename = "role__title")]
    role_title: String,
    role_count: i64,
}

#[derive(Debug, Serialize)]
struct Landing {
    members: i64,
    org_type_counts: Vec<OrgCount>,
    enablers_mentors_count: Vec<RoleCount>,
    ig_count: i64,
    learning_circle_count: i64,
}

async fn count(pool: &MySqlPool, sql: &'static str) -> sqlx::Result<i64> {
    sqlx::query_scalar(sql).fetch_one(pool).await
}

/// Computes the five counters and the envelope bytes.
async fn build(pool: MySqlPool) -> Result<Bytes, ApiError> {
    let orgs = sqlx::query_as::<_, OrgCount>(
        "SELECT org_type, COUNT(org_type) AS org_count FROM organization
         WHERE org_type IN ('College', 'Company', 'Community') GROUP BY org_type ORDER BY org_type",
    )
    .fetch_all(&pool);
    let roles = sqlx::query_as::<_, RoleCount>(
        "SELECT r.title AS role__title, COUNT(r.title) AS role_count FROM user_role_link l
         JOIN role r ON r.id = l.role_id WHERE r.title IN ('Mentor', 'Enabler') GROUP BY r.title ORDER BY r.title",
    )
    .fetch_all(&pool);
    let (members, org_type_counts, enablers_mentors_count, ig_count, learning_circle_count) = tokio::try_join!(
        count(&pool, "SELECT COUNT(*) FROM `user` WHERE suspended_at IS NULL AND suspended_by IS NULL"),
        orgs,
        roles,
        count(&pool, "SELECT COUNT(*) FROM interest_group"),
        count(&pool, "SELECT COUNT(*) FROM learning_circle"),
    )?;
    let landing = Landing { members, org_type_counts, enablers_mentors_count, ig_count, learning_circle_count };
    envelope::success_bytes(&landing).map_err(ApiError::internal)
}

/// `GET public/global-count/`.
pub async fn global(State(st): State<SiteState>) -> ApiResult<Response> {
    let pool = st.core.pool.clone();
    let bytes = st
        .global_count
        .try_get_with((), async move { build(pool).await })
        .await
        .map_err(|e: Arc<ApiError>| ApiError::internal(anyhow::anyhow!("global count: {e}")))?;
    Ok(envelope::json_bytes(StatusCode::OK, bytes))
}
