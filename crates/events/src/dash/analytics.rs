//! `GET dashboard/events/manage/{id}/analytics/` (`EventAnalyticsAPI`,
//! `analytics_views.py`): a live event's interest, task, ticket and
//! feedback figures, for its managers.
//!
//! Tickets (`user_ticket` connections) have no writer yet, so the RSVP and
//! attendance figures read 0, as in Django (W4-EVT-10).

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDate;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::permission::Permission;
use serde_json::{Value, json};

use super::{access, load, not_found};
use crate::EventsState;

/// The tasks linked to event `?` that are not deleted.
const TASKS: &str = "SELECT id FROM task_list WHERE event_id = ? AND is_deleted = 0";

/// One task's breakdown row: id, title, hashtag, karma, status, approved
/// completions and the karma they earned.
type TaskStat = (String, String, String, Option<i64>, Option<String>, i64, i64);

/// `attendance_rate`: `f"{a / r * 100:.2f}%"`, `0.00%` without RSVPs.
///
/// ```
/// use events::dash::analytics::rate;
/// assert_eq!((rate(1, 3), rate(0, 0), rate(2, 2)), ("33.33%".into(), "0.00%".into(), "100.00%".into()));
/// ```
#[allow(clippy::cast_precision_loss)] // counts far below 2^52
pub fn rate(attended: i64, rsvps: i64) -> String {
    if rsvps > 0 { format!("{:.2}%", attended as f64 / rsvps as f64 * 100.0) } else { "0.00%".into() }
}

/// `round(avg, 2) if avg else None`.
///
/// ```
/// use events::dash::analytics::average;
/// assert_eq!((average(Some(4.256)), average(Some(0.0)), average(None)), (Some(4.26), None, None));
/// ```
pub fn average(avg: Option<f64>) -> Option<f64> {
    avg.filter(|a| *a != 0.0).and_then(|a| format!("{a:.2}").parse().ok())
}

/// One scalar count for the event.
async fn count(conn: &mut sqlx::MySqlConnection, sql: &str, id: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).bind(id).fetch_one(conn).await
}

/// `GET manage/{id}/analytics/`.
pub async fn analytics(State(st): State<EventsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    let ev = load(&mut conn, &id, true, false).await?.ok_or_else(not_found)?;
    let admin = core.permissions.everywhere(&user, Permission::EventViewAny).await?;
    if !admin && !access::manages(&mut conn, user.id(), &ev.id).await? {
        return Err(ApiError::bad("You do not have permission to view analytics for this event."));
    }
    let c = &mut *conn;
    let (total_tasks, approved, pending): (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), CAST(COALESCE(SUM(approval_status = 'approved'), 0) AS SIGNED),
                CAST(COALESCE(SUM(approval_status = 'pending'), 0) AS SIGNED)
           FROM task_list WHERE event_id = ? AND is_deleted = 0",
    )
    .bind(&ev.id)
    .fetch_one(&mut *c)
    .await?;
    let interests = count(c, "SELECT COUNT(*) FROM events_interest WHERE event_id = ?", &ev.id).await?;
    let (rsvps, attended): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), CAST(COALESCE(SUM(ticket_status = 'active'), 0) AS SIGNED)
           FROM events_connection WHERE event_id = ? AND entity_type = 'user_ticket'",
    )
    .bind(&ev.id)
    .fetch_one(&mut *c)
    .await?;
    let repeat: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT o.entity_id) FROM events_connection o
          WHERE o.entity_type = 'user_ticket' AND o.ticket_status = 'active' AND o.event_id <> ?
            AND o.entity_id IN (SELECT a.entity_id FROM events_connection a WHERE a.event_id = ?
                                  AND a.entity_type = 'user_ticket' AND a.ticket_status = 'active')",
    )
    .bind(&ev.id)
    .bind(&ev.id)
    .fetch_one(&mut *c)
    .await?;
    let (avg, ratings): (Option<f64>, i64) = sqlx::query_as(
        "SELECT CAST(AVG(rating) AS DOUBLE), COUNT(id) FROM company_feedback WHERE interaction_type = 'EVENT' AND entity_id = ?",
    )
    .bind(&ev.id)
    .fetch_one(&mut *c)
    .await?;
    let trend: Vec<(Option<NaiveDate>, i64)> = sqlx::query_as(
        "SELECT DATE(expressed_at) AS d, COUNT(id) FROM events_interest WHERE event_id = ? GROUP BY d ORDER BY d",
    )
    .bind(&ev.id)
    .fetch_all(&mut *c)
    .await?;
    let (completions, karma): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*), CAST(COALESCE(SUM(karma), 0) AS SIGNED) FROM karma_activity_log
          WHERE appraiser_approved = 1 AND task_id IN ({TASKS})"
    )))
    .bind(&ev.id)
    .fetch_one(&mut *c)
    .await?;
    let tasks: Vec<TaskStat> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT t.id, t.title, t.hashtag, CAST(t.karma AS SIGNED), t.approval_status,
                (SELECT COUNT(*) FROM karma_activity_log k WHERE k.task_id = t.id AND k.appraiser_approved = 1),
                (SELECT CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) FROM karma_activity_log k
                  WHERE k.task_id = t.id AND k.appraiser_approved = 1)
           FROM task_list t WHERE t.id IN ({TASKS}) ORDER BY t.id"
    )))
    .bind(&ev.id)
    .fetch_all(&mut *c)
    .await?;
    drop(conn);
    let breakdown: Vec<Value> = tasks
        .into_iter()
        .map(|(id, title, hashtag, karma, status, done, awarded)| {
            json!({ "task_id": id, "title": title, "hashtag": hashtag, "karma": karma, "approval_status": status,
                    "completions": done, "total_karma_awarded": awarded })
        })
        .collect();
    let trend: Vec<Value> = trend
        .into_iter()
        .map(|(d, n)| json!({ "date": d.map(|d| d.format("%Y-%m-%d").to_string()), "count": n }))
        .collect();
    let data = json!({
        "summary": {
            "total_interests": interests,
            "total_tasks": total_tasks,
            "approved_tasks": approved,
            "pending_tasks": pending,
            "total_task_completions": completions,
            "total_karma_awarded": karma,
            "total_rsvps": rsvps,
            "total_attendance": attended,
            "attendance_rate": rate(attended, rsvps),
            "repeat_attendees": repeat,
            "learner_satisfaction": { "average_rating": average(avg), "rating_count": ratings },
        },
        "interest_trend": trend,
        "task_breakdown": breakdown,
    });
    Ok(envelope::ok_with(&Message::general("Event analytics retrieved."), &data))
}
