//! `GET info/`, `edit/` and `delete/{circle_id}/` (`LearningCircleView.get`
//! with an id, views:61-69; `LearningCircleDetailSerializer`, ser:108-201):
//! one circle for any login.
//!
//! What changed:
//! - an unknown circle is 400 "Learning Circle not found" (W4-LC-2: 500);
//! - `next_meetup` is the newest meeting that has not ended, with its
//!   creator's name, else the next date of a recurring last meeting in
//!   UTC (W4-LC-8: the newest unreported meeting, even long past, and the
//!   server's clock); a recurrence Django could not read is a `null` date;
//! - `next_meetup.meet_code` is shown to the meeting's creator only
//!   (W4-LC-17), and `meet_link` to the circle's members and creator only
//!   (W4-LC-18, A-Q3).
//!
//! `rank` and `total_karma` are the cached columns a Python cron writes.

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::CirclesState;
use crate::access::{self, Meeting, NO_CIRCLE};
use crate::meetings::rows::coord;
use crate::meetings::time::{self, ENDS_AT};
use crate::people;

/// A detail read.
pub const FETCHED: &str = "Learning Circle fetched successfully";

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    ig: String,
    title: String,
    description: String,
    org: Option<String>,
    created_by: String,
    creator_name: Option<String>,
    creator_muid: Option<String>,
    total_members: i64,
    cached_rank: i32,
    cached_total_karma: i32,
}

#[derive(Serialize)]
struct Creator {
    id: String,
    full_name: Option<String>,
    profile_pic: Option<String>,
    muid: Option<String>,
}

#[derive(Serialize)]
struct Detail {
    id: String,
    ig: String,
    title: String,
    description: String,
    org: Option<String>,
    created_by: Creator,
    total_members: i64,
    rank: i32,
    total_karma: i32,
    next_meetup: Value,
}

/// `GET info/`, `edit/` and `delete/{circle_id}/`.
pub async fn detail(
    State(st): State<CirclesState>,
    user: AuthUser,
    Path(circle_id): Path<String>,
) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let sql = format!(
        "SELECT lc.id, ig.name AS ig, lc.title, lc.description, o.title AS org, lc.created_by, \
         u.full_name AS creator_name, u.muid AS creator_muid, {} AS total_members, lc.cached_rank, \
         lc.cached_total_karma FROM learning_circle lc JOIN interest_group ig ON ig.id = lc.ig_id \
         LEFT JOIN organization o ON o.id = lc.org_id LEFT JOIN `user` u ON u.id = lc.created_by WHERE lc.id = ?",
        super::MEMBERS
    );
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(&circle_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| ApiError::bad(NO_CIRCLE))?;
    let sees_link = access::standing_of(pool, &row.id, &row.created_by, user.id()).await?.belongs();
    let next_meetup = next_meetup(pool, &row.id, user.id(), sees_link, access::now()).await?;
    let pictures = people::pictures(&st.core, std::slice::from_ref(&row.created_by)).await;
    let detail = Detail {
        created_by: Creator {
            profile_pic: pictures.get(&row.created_by).cloned().flatten(),
            id: row.created_by,
            full_name: row.creator_name,
            muid: row.creator_muid,
        },
        id: row.id,
        ig: row.ig,
        title: row.title,
        description: row.description,
        org: row.org,
        total_members: row.total_members,
        rank: row.cached_rank,
        total_karma: row.cached_total_karma,
        next_meetup,
    };
    Ok(envelope::ok_with(&Message::general(FETCHED), &detail))
}

/// The scheduled meeting with `is_scheduled: true`, the suggested next
/// date with `is_scheduled: false`, or `null`.
async fn next_meetup(
    pool: &MySqlPool,
    circle: &str,
    viewer: &str,
    sees_link: bool,
    now: NaiveDateTime,
) -> sqlx::Result<Value> {
    let columns = "m.id, m.circle_id, m.meet_code, m.title, m.description, m.mode, m.is_report_needed, \
                   m.report_description, m.coord_x, m.coord_y, m.meet_place, m.meet_link, m.meet_time, m.duration, \
                   m.is_report_submitted, m.is_approved, m.report_text, m.created_by, m.is_recurring, \
                   m.recurrence_type, m.recurrence";
    let sql = format!(
        "SELECT {columns} FROM circle_meeting_log m WHERE m.circle_id = ? AND {ENDS_AT} > ? \
         ORDER BY m.meet_time DESC, m.id DESC LIMIT 1"
    );
    let open: Option<Meeting> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(circle).bind(now).fetch_optional(pool).await?;
    if let Some(m) = open {
        let name = platform::db::full_name(pool, &m.created_by).await?;
        return Ok(scheduled(m, name.as_deref(), viewer, sees_link, now));
    }
    let sql = format!(
        "SELECT {columns} FROM circle_meeting_log m WHERE m.circle_id = ? ORDER BY m.meet_time DESC, m.id DESC LIMIT 1"
    );
    let last: Option<Meeting> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(circle).fetch_optional(pool).await?;
    Ok(last.map_or(Value::Null, |m| suggestion(&m, now.date())))
}

/// `CircleMeetingLogListSerializer` of `m` with `created_by` (its
/// creator's name) and `is_scheduled: true`.
fn scheduled(m: Meeting, creator: Option<&str>, viewer: &str, sees_link: bool, now: NaiveDateTime) -> Value {
    json!({
        "id": m.id,
        "circle": m.circle_id,
        "meet_code": (m.created_by == viewer).then_some(m.meet_code),
        "title": m.title,
        "description": m.description,
        "mode": m.mode,
        "is_recurring": m.is_recurring,
        "recurrence_type": m.recurrence_type,
        "recurrence": m.recurrence,
        "is_report_needed": m.is_report_needed,
        "report_description": m.report_description,
        "coord_x": coord(m.coord_x),
        "coord_y": coord(m.coord_y),
        "meet_place": m.meet_place,
        "meet_link": m.meet_link.filter(|_| sees_link),
        "meet_time": drf_datetime(m.meet_time),
        "duration": m.duration,
        "created_by": creator,
        "is_started": time::started(m.meet_time, now),
        "is_ended": time::ended(m.meet_time, m.duration, now),
        "is_report_submitted": m.is_report_submitted,
        "is_scheduled": true,
    })
}

/// The next date of a recurring last meeting, or `null` for one that does
/// not recur.
///
/// The date is `null` when the recurrence cannot be read.
fn suggestion(m: &Meeting, today: chrono::NaiveDate) -> Value {
    if !m.is_recurring {
        return Value::Null;
    }
    let date = match (m.recurrence_type.as_deref(), m.recurrence) {
        (Some("weekly"), Some(day)) => time::next_weekday(today, day),
        (Some("monthly"), Some(day)) => time::next_month_day(today, day),
        _ => None,
    };
    json!({"is_scheduled": false, "meet_time": date.map(|d| d.format("%Y-%m-%d").to_string())})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meeting() -> Meeting {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).and_then(|d| d.and_hms_opt(10, 0, 0)).unwrap();
        Meeting {
            id: "m".into(),
            circle_id: "c".into(),
            meet_code: "AB12CD".into(),
            title: "T".into(),
            description: "D".into(),
            mode: "online".into(),
            is_report_needed: false,
            report_description: None,
            coord_x: 0.0,
            coord_y: 0.0,
            meet_place: "Zoom".into(),
            meet_link: Some("https://x".into()),
            meet_time: t,
            duration: 1,
            is_report_submitted: false,
            is_approved: false,
            report_text: None,
            created_by: "mc".into(),
            is_recurring: true,
            recurrence_type: Some("weekly".into()),
            recurrence: Some(1),
        }
    }

    #[test]
    fn a_suggestion_reads_the_recurrence_and_never_fails() {
        let fri = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        let m = meeting();
        assert_eq!(suggestion(&m, fri), json!({"is_scheduled": false, "meet_time": "2026-12-28"}));
        let monthly = Meeting { recurrence_type: Some("monthly".into()), recurrence: Some(3), ..meeting() };
        assert_eq!(suggestion(&monthly, fri), json!({"is_scheduled": false, "meet_time": "2027-01-03"}));
        let odd = Meeting { recurrence_type: Some("daily".into()), ..meeting() };
        assert_eq!(suggestion(&odd, fri), json!({"is_scheduled": false, "meet_time": null}));
        let missing = Meeting { recurrence: None, ..meeting() };
        assert_eq!(suggestion(&missing, fri), json!({"is_scheduled": false, "meet_time": null}));
        assert_eq!(suggestion(&Meeting { is_recurring: false, ..meeting() }, fri), Value::Null);
    }

    #[test]
    fn a_scheduled_meeting_hides_the_code_and_link_from_whom_django_showed_them() {
        let m = meeting();
        let now = m.meet_time;
        let out = scheduled(m.clone(), Some("Lead"), "mc", true, now);
        assert_eq!((out["meet_code"].clone(), out["meet_link"].clone()), (json!("AB12CD"), json!("https://x")));
        assert_eq!((out["created_by"].clone(), out["is_started"].clone()), (json!("Lead"), json!(true)));
        let out = scheduled(m, None, "other", false, now);
        assert_eq!((out["meet_code"].clone(), out["meet_link"].clone()), (Value::Null, Value::Null));
        let keys: Vec<&str> = out.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 22);
        assert_eq!(keys[17..], ["created_by", "is_started", "is_ended", "is_report_submitted", "is_scheduled"]);
    }
}
