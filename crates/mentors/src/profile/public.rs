//! `public/profile/{id}/` and `public/availability/{id}/` (Django
//! `MentorPublicProfileAPI`, mentor_views.py:832-855;
//! `MentorPublicAvailabilityAPI`, availability_views.py:150-174), for any
//! signed-in user, by mentor profile id.
//!
//! A deactivated mentor is not shown: both answer "not found" (Q5,
//! W4-MEN-10).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::availability::{SELECT, Slot};
use crate::profiles::{self, Audience, MentorRow};
use crate::{MentorsState, model};

/// The active, approved mentor with profile `id`.
async fn shown_mentor(conn: &mut MySqlConnection, id: &str) -> ApiResult<MentorRow> {
    let Some(m) = profiles::by_id(&mut *conn, id).await?.filter(|m| m.is_active) else {
        return Err(ApiError::coded(404, model::NO_PROFILE));
    };
    let approved: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM mentor_application WHERE user_id = ? AND status = 'APPROVED')")
            .bind(&m.user_id)
            .fetch_one(conn)
            .await?;
    if !approved {
        return Err(ApiError::coded(403, "This user is not an approved mentor."));
    }
    Ok(m)
}

/// GET `public/profile/{id}/`: the profile with approved applications only,
/// without review notes.
///
/// # Errors
/// 404, 403, or a failed query.
pub async fn profile(State(st): State<MentorsState>, _user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let m = shown_mentor(&mut conn, &id).await?;
    let data =
        profiles::details(&mut conn, std::slice::from_ref(&m), Audience::Public).await?.pop().unwrap_or_default();
    Ok(ok(&data))
}

/// GET `public/availability/{id}/`: the mentor's active slots.
///
/// # Errors
/// 404, 403, or a failed query.
pub async fn availability(
    State(st): State<MentorsState>,
    _user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let m = shown_mentor(&mut conn, &id).await?;
    // By weekday, start time, then id (W4-MEN-39); Django's list had no order.
    let sql = format!("{SELECT} WHERE s.mentor_user_id = ? AND s.is_active = 1 ORDER BY s.weekday, s.start_time, s.id");
    let slots: Vec<Slot> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&m.user_id).fetch_all(&mut *conn).await?;
    let data: Vec<Value> = slots.iter().map(Slot::json).collect();
    Ok(ok(&data))
}
