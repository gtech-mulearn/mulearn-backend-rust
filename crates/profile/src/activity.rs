//! `user-log/`, `user-log/{muid}/` and `badges/{muid}`.

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope;
use platform::time::py_str_datetime;
use platform::{ApiError, ApiResult};
use serde::Serialize;
use serde_json::json;
use sqlx::MySqlPool;

use crate::ProfileState;
use crate::users;

/// Hashtags of the TFP tasks shown as badges, in display order.
pub const BADGE_HASHTAGS: [&str; 3] = ["#tfp2.0-scratch", "#tfp2.0-command-line", "#tfp2.0-git-github"];

#[derive(Serialize, sqlx::FromRow)]
struct LogOut {
    task_name: String,
    karma: i32,
    #[serde(skip)]
    created_at: NaiveDateTime,
    #[sqlx(skip)]
    created_date: String,
}

async fn log_of(pool: &MySqlPool, user_id: &str) -> ApiResult<Response> {
    let mut rows: Vec<LogOut> = sqlx::query_as(
        "SELECT t.title AS task_name, k.karma, k.created_at FROM karma_activity_log k
         JOIN task_list t ON t.id = k.task_id
         WHERE k.user_id = ? AND k.appraiser_approved = 1
         ORDER BY k.created_at DESC, k.id DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    for r in &mut rows {
        r.created_date = py_str_datetime(r.created_at);
    }
    Ok(envelope::ok(&rows))
}

/// `GET user-log/`: the caller's approved karma log, newest first.
pub async fn own_log(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    log_of(&st.core.pool, user.id()).await
}

/// `GET user-log/{muid}/`: a public profile's approved karma log.
pub async fn public_log(State(st): State<ProfileState>, Path(muid): Path<String>) -> ApiResult<Response> {
    let id = users::public_user_id(&st.core.pool, &muid).await?;
    log_of(&st.core.pool, &id).await
}

/// `GET badges/{muid}`: titles of the TFP tasks the user completed.
///
/// Only approved logs count (Django counted a submission before review).
pub async fn badges(State(st): State<ProfileState>, Path(muid): Path<String>) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let user: Option<(String, String)> = sqlx::query_as(
        "SELECT u.id, u.full_name FROM `user` u
         WHERE u.muid = ? AND u.suspended_at IS NULL AND u.suspended_by IS NULL",
    )
    .bind(&muid)
    .fetch_optional(pool)
    .await?;
    let Some((id, full_name)) = user else {
        return Err(ApiError::bad_response(json!("The given muid seems to be invalid")));
    };
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT t.hashtag, t.title FROM karma_activity_log k
         JOIN task_list t ON t.id = k.task_id
         WHERE k.user_id = ? AND k.appraiser_approved = 1 AND t.hashtag IN (?, ?, ?)
         ORDER BY k.id",
    )
    .bind(&id)
    .bind(BADGE_HASHTAGS[0])
    .bind(BADGE_HASHTAGS[1])
    .bind(BADGE_HASHTAGS[2])
    .fetch_all(pool)
    .await?;
    let completed: Vec<&str> = BADGE_HASHTAGS
        .iter()
        .filter_map(|tag| rows.iter().find(|(h, _)| h == tag).map(|(_, title)| title.as_str()))
        .collect();
    Ok(envelope::ok(&json!({"full_name": full_name, "completed_tasks": completed})))
}
