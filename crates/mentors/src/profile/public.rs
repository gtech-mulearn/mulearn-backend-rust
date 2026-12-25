//! `public/profile/{id}/` and `public/availability/{id}/` (Django
//! `MentorPublicProfileAPI`, mentor_views.py:832-855;
//! `MentorPublicAvailabilityAPI`, availability_views.py:150-174), for any
//! signed-in user, by mentor profile id.
//!
//! A deactivated mentor is not shown: both answer "not found" (Q5,
//! W4-MEN-10).

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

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

/// One availability slot (`AvailabilitySlotSerializer`).
#[derive(sqlx::FromRow)]
struct Slot {
    id: String,
    mentor_user_id: String,
    ig_id: Option<String>,
    ig_name: Option<String>,
    weekday: i64,
    start_time: NaiveTime,
    end_time: NaiveTime,
    timezone: String,
    is_active: bool,
    valid_from: Option<NaiveDate>,
    valid_to: Option<NaiveDate>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

/// DRF's `TimeField` text.
///
/// ```
/// use chrono::NaiveTime;
/// assert_eq!(mentors::profile::public::drf_time(NaiveTime::from_hms_opt(9, 5, 0).unwrap()), "09:05:00");
/// ```
pub fn drf_time(t: NaiveTime) -> String {
    t.format("%H:%M:%S%.f").to_string()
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
    let slots: Vec<Slot> = sqlx::query_as(
        "SELECT s.id, s.mentor_user_id, s.ig_id, ig.name AS ig_name, CAST(s.weekday AS SIGNED) AS weekday, s.start_time, \
         s.end_time, s.timezone, s.is_active = 1 AS is_active, s.valid_from, s.valid_to, s.created_at, s.updated_at \
         FROM mentor_availability_slot s LEFT JOIN interest_group ig ON ig.id = s.ig_id \
         WHERE s.mentor_user_id = ? AND s.is_active = 1 ORDER BY s.weekday, s.start_time, s.id",
    )
    .bind(&m.user_id)
    .fetch_all(&mut *conn)
    .await?;
    let data: Vec<Value> = slots
        .into_iter()
        .map(|s| {
            let no_group = s.ig_id.is_none();
            let mut row = json!({
                "id": s.id,
                "mentor_user_id": s.mentor_user_id,
                "ig_id": s.ig_id,
                "ig_name": s.ig_name,
                "weekday": s.weekday,
                "start_time": drf_time(s.start_time),
                "end_time": drf_time(s.end_time),
                "timezone": s.timezone,
                "is_active": s.is_active,
                "valid_from": s.valid_from.map(|d| d.to_string()),
                "valid_to": s.valid_to.map(|d| d.to_string()),
                "created_at": drf_datetime(s.created_at),
                "updated_at": drf_datetime(s.updated_at),
            });
            if no_group && let Value::Object(map) = &mut row {
                // DRF skips `ig.name` when the slot has no group.
                map.shift_remove("ig_name");
            }
            row
        })
        .collect();
    Ok(ok(&data))
}
