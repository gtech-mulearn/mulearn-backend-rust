//! GET `analytics/personal/` (Django `MentorPersonalAnalyticsAPI`,
//! analytics_views.py:12-89): the caller's sessions, karma, hours and
//! ratings. Deleted sessions count nowhere (W4-MEN-14); `karma_earned`
//! stays 0 until mentor karma is designed (Q7: Django summed a table that
//! nothing writes).

use axum::extract::State;
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiResult, ok};
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::{MentorsState, access};

/// The counts of one statement.
#[derive(sqlx::FromRow)]
struct Totals {
    total: i64,
    completed: i64,
    upcoming: i64,
    cancelled: i64,
    minutes: i64,
    average: Option<f64>,
    rated: i64,
    profile_hours: Option<String>,
}

/// One recent feedback row.
#[derive(sqlx::FromRow)]
struct Recent {
    session_id: String,
    session_title: Option<String>,
    rating: Option<i64>,
    feedback: Option<String>,
    date: NaiveDateTime,
}

/// Mentee links of the caller's live sessions. Binds the user.
const MENTEE_LINKS: &str = "FROM mentorship_session_user_link e JOIN mentorship_session s ON s.id = e.session_id \
     WHERE s.created_by = ? AND s.is_deleted = 0 AND e.participant_role = 'MENTEE'";

/// Hours from minutes, to two places (`round(minutes / 60, 2)`).
///
/// ```
/// assert_eq!(mentors::profile::analytics::hours(90), 1.5);
/// assert_eq!(mentors::profile::analytics::hours(1), 0.02);
/// assert_eq!(mentors::profile::analytics::hours(0), 0.0);
/// ```
pub fn hours(minutes: i64) -> f64 {
    (minutes as f64 / 60.0 * 100.0).round() / 100.0
}

/// GET `analytics/personal/`.
///
/// # Errors
/// 403 without the Mentor role, or a failed query.
pub async fn personal(State(st): State<MentorsState>, user: AuthUser) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let me = user.id();
    let sql = format!(
        "SELECT \
         (SELECT COUNT(*) FROM mentorship_session s WHERE s.created_by = ? AND s.is_deleted = 0) AS total, \
         (SELECT COUNT(*) FROM mentorship_session s WHERE s.created_by = ? AND s.is_deleted = 0 AND s.status = 'COMPLETED') AS completed, \
         (SELECT COUNT(*) FROM mentorship_session s WHERE s.created_by = ? AND s.is_deleted = 0 AND s.status = 'SCHEDULED') AS upcoming, \
         (SELECT COUNT(*) FROM mentorship_session s WHERE s.created_by = ? AND s.is_deleted = 0 AND s.status = 'CANCELLED') AS cancelled, \
         (SELECT CAST(COALESCE(SUM(l.contributed_minutes), 0) AS SIGNED) FROM mentorship_session_user_link l \
          JOIN mentorship_session s ON s.id = l.session_id WHERE l.user_id = ? AND l.participant_role = 'MENTOR' \
          AND s.is_deleted = 0) AS minutes, \
         (SELECT CAST(AVG(e.rating) AS DOUBLE) {MENTEE_LINKS} AND e.rating IS NOT NULL) AS average, \
         (SELECT COUNT(*) {MENTEE_LINKS} AND e.rating IS NOT NULL) AS rated, \
         (SELECT m.hours FROM user_mentor m WHERE m.user_id = ? ORDER BY m.created_at, m.id LIMIT 1) AS profile_hours"
    );
    let mut q = sqlx::query_as::<_, Totals>(sqlx::AssertSqlSafe(sql));
    for _ in 0..8 {
        q = q.bind(me);
    }
    let mut conn = st.core.pool.acquire().await?;
    let t = q.fetch_one(&mut *conn).await?;
    let recent_sql = format!(
        "SELECT e.session_id, s.title AS session_title, CAST(e.rating AS SIGNED) AS rating, e.feedback, \
         e.created_at AS date {MENTEE_LINKS} AND e.feedback IS NOT NULL AND e.feedback <> '' \
         ORDER BY e.created_at DESC, e.id LIMIT 10"
    );
    let recent: Vec<Recent> = sqlx::query_as(sqlx::AssertSqlSafe(recent_sql)).bind(me).fetch_all(&mut *conn).await?;
    let recent: Vec<Value> = recent
        .into_iter()
        .map(|f| {
            json!({
                "session_id": f.session_id,
                "session_title": f.session_title,
                "rating": f.rating,
                "feedback": f.feedback,
                "date": drf_datetime(f.date),
            })
        })
        .collect();
    Ok(ok(&json!({
        "sessions": {"total": t.total, "completed": t.completed, "upcoming": t.upcoming, "cancelled": t.cancelled},
        "karma_earned": 0,
        "hours_contributed": hours(t.minutes),
        "profile_hours": t.profile_hours,
        "rating": {"average": t.average, "count": t.rated},
        "recent_feedback": recent,
    })))
}
