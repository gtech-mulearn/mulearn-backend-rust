//! `GET dashboard/events/calendar/` (`EventCalendarAPI`, `public_views.py`):
//! the events the viewer may see (a login widens them) that are published,
//! ongoing or completed and overlap `start_date`..`end_date` (`YYYY-MM-DD`,
//! both days included, at most 93 days: W4-EVT-12, Django allowed 94),
//! ordered by start, then end, then id.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Days, NaiveDate, NaiveDateTime};
use platform::auth::MaybeUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::query_last;
use platform::sql::{Arg, Where};
use platform::time::{drf_datetime, strptime_ymd};
use serde_json::{Value, json};

use crate::EventsState;
use crate::visibility::{self, Viewer};

/// The window `[start, end + 1 day)` of the two query days, or Django's
/// refusal.
///
/// ```
/// use events::dash::calendar::window;
/// assert!(window(Some("2026-01-01"), Some("2026-04-03")).is_ok());
/// assert_eq!(window(Some("2026-01-01"), Some("2026-04-04")).unwrap_err(), "Date range must not exceed 93 days.");
/// assert_eq!(window(Some("2026-01-02"), Some("2026-01-01")).unwrap_err(), "start_date must be before or equal to end_date.");
/// assert_eq!(window(Some("2026-1-2"), Some("x")).unwrap_err(), "Invalid date format. Use YYYY-MM-DD.");
/// assert_eq!(window(None, Some("2026-01-01")).unwrap_err(), "Both start_date and end_date query parameters are required.");
/// ```
///
/// # Errors
/// Django's text.
pub fn window(start: Option<&str>, end: Option<&str>) -> Result<(NaiveDateTime, NaiveDateTime), &'static str> {
    let (Some(start), Some(end)) = (start.filter(|s| !s.is_empty()), end.filter(|s| !s.is_empty())) else {
        return Err("Both start_date and end_date query parameters are required.");
    };
    let bad = "Invalid date format. Use YYYY-MM-DD.";
    let from = strptime_ymd(start).ok_or(bad)?;
    let to = strptime_ymd(end).ok_or(bad)?.checked_add_days(Days::new(1)).ok_or(bad)?;
    if from >= to {
        return Err("start_date must be before or equal to end_date.");
    }
    if (to - from).num_days() > 93 {
        return Err("Date range must not exceed 93 days.");
    }
    let at = |d: NaiveDate| d.and_time(chrono::NaiveTime::MIN);
    Ok((at(from), at(to)))
}

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    title: String,
    slug: Option<String>,
    status: String,
    start_datetime: NaiveDateTime,
    end_datetime: NaiveDateTime,
    venue_type: String,
    organiser_type: String,
    org_title: Option<String>,
    ig_name: Option<String>,
    category_name: Option<String>,
    is_featured: bool,
}

/// `EventCalendarItemSerializer.get_organiser_name`.
fn organiser_name(r: &Row) -> &str {
    let name = match r.organiser_type.as_str() {
        "campus" | "company" => r.org_title.as_deref(),
        "global_ig" | "campus_ig" => r.ig_name.as_deref(),
        _ => None,
    };
    name.unwrap_or("muLearn")
}

/// `GET calendar/`.
pub async fn calendar(
    State(st): State<EventsState>,
    MaybeUser(user): MaybeUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let (start, end) = window(query_last(raw, "start_date").as_deref(), query_last(raw, "end_date").as_deref())
        .map_err(ApiError::bad)?;
    let mut w = Where::default();
    w.and("e.deleted_at IS NULL AND e.status IN ('published', 'ongoing', 'completed')", []);
    w.and("e.start_datetime < ? AND e.end_datetime > ?", [Arg::Time(end), Arg::Time(start)]);
    visibility::condition(&Viewer::of(&st.core.pool, user.as_ref()).await?, &mut w);
    let sql = format!(
        "SELECT e.id, e.title, e.slug, e.status, e.start_datetime, e.end_datetime, e.venue_type, e.organiser_type,
                o.title AS org_title, ig.name AS ig_name, c.name AS category_name, e.is_featured
         FROM events e
         LEFT JOIN organization o ON o.id = e.organiser_org_id
         LEFT JOIN interest_group ig ON ig.id = e.organiser_ig_id
         LEFT JOIN categories c ON c.id = e.category_id
         WHERE {} ORDER BY e.start_datetime, e.end_datetime, e.id",
        w.sql()
    );
    let rows: Vec<Row> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_all(&st.core.pool).await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id, "title": r.title, "slug": r.slug, "status": r.status,
                "start": drf_datetime(r.start_datetime), "end": drf_datetime(r.end_datetime),
                "venue_type": r.venue_type, "organiser_name": organiser_name(r), "category_name": r.category_name,
                "is_featured": r.is_featured,
            })
        })
        .collect();
    Ok(envelope::ok(&data))
}
