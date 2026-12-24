//! `GET circle-health/` and `GET recent-activity/`: Django's `CampusCircleHealthAPIView` and
//! `CampusRecentActivityAPIView` (`dashboard_views.py`), also the summary's last two parts.
//!
//! Circle health lists every learning circle of the caller's college by id, in one query: accepted
//! members, meetings since the period's start (`period` as on the summary) and the last of them, and a
//! `status` of `active` (two or more), `slow` (one) or `inactive`. Recent activity is the circles created
//! there, newest first (then by id), with their creators' pictures in one batch; `limit` is 10 by
//! default, 400 when it is not an integer, and kept within 1..=50 (Django answered 500: W3-CMP-11).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Duration, NaiveDateTime, Utc};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::media::Picture;
use platform::pagination::query_last;
use platform::time::py_isoformat_utc;
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::home::period;
use super::{college_of, not_linked};
use crate::CampusState;

/// The 400 for a `limit` that is not an integer.
pub const BAD_LIMIT: &str = "Invalid limit. It must be an integer.";
/// The most activity items one call returns.
pub const MAX_LIMIT: i64 = 50;

/// The `status` of a circle with `sessions` meetings in the window.
///
/// ```
/// use campus::college::circles::status;
/// assert_eq!((status(3), status(2), status(1), status(0)), ("active", "active", "slow", "inactive"));
/// ```
pub fn status(sessions: i64) -> &'static str {
    match sessions {
        2.. => "active",
        1 => "slow",
        _ => "inactive",
    }
}

/// `limit` of `raw` (its last value): 10 when absent, clamped to 1..=[`MAX_LIMIT`].
///
/// # Errors
/// 400 [`BAD_LIMIT`] for a value Python's `int()` refuses.
///
/// ```
/// use campus::college::circles::limit;
/// assert_eq!((limit(None).unwrap(), limit(Some("limit=7")).unwrap(), limit(Some("limit= 3 ")).unwrap()), (10, 7, 3));
/// assert_eq!((limit(Some("limit=500")).unwrap(), limit(Some("limit=-4")).unwrap(), limit(Some("limit=0")).unwrap()), (50, 1, 1));
/// assert!(limit(Some("limit=ten")).is_err() && limit(Some("limit=")).is_err());
/// ```
pub fn limit(raw: Option<&str>) -> ApiResult<i64> {
    let Some(text) = query_last(raw, "limit") else { return Ok(10) };
    let n = platform::py::int(&text).ok_or_else(|| ApiError::bad(BAD_LIMIT))?;
    Ok(i64::try_from(n.clamp(1, i128::from(MAX_LIMIT))).unwrap_or(MAX_LIMIT))
}

/// The learning circles of `college`.
///
/// # Errors
/// A failed query.
pub async fn count(pool: &MySqlPool, college: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM learning_circle WHERE org_id = ?").bind(college).fetch_one(pool).await
}

/// One circle's health, as the query reads it.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Health {
    /// The circle.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its interest group.
    pub ig_id: String,
    /// The group's name.
    pub ig_name: Option<String>,
    /// Accepted member links.
    pub members: i64,
    /// Meetings in the window.
    pub sessions: i64,
    /// The last of them.
    pub last_meet: Option<NaiveDateTime>,
}

impl Health {
    /// The row in Django's keys.
    ///
    /// ```
    /// use campus::college::circles::Health;
    /// let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(8, 0, 0).unwrap();
    /// let h = Health { id: "lc".into(), title: "Rust".into(), ig_id: "ig".into(), ig_name: None, members: 4, sessions: 1, last_meet: Some(t) };
    /// assert_eq!(
    ///     h.json().to_string(),
    ///     r#"{"circle_id":"lc","circle_name":"Rust","ig_id":"ig","ig_name":null,"member_count":4,"sessions_per_month":1,"last_session_at":"2026-12-01T08:00:00+00:00","status":"slow"}"#
    /// );
    /// ```
    pub fn json(&self) -> Value {
        json!({
            "circle_id": self.id,
            "circle_name": self.title,
            "ig_id": self.ig_id,
            "ig_name": self.ig_name,
            "member_count": self.members,
            "sessions_per_month": self.sessions,
            "last_session_at": self.last_meet.map(py_isoformat_utc),
            "status": status(self.sessions),
        })
    }
}

/// The circle health query: `since` twice, then the college.
pub const HEALTH: &str = "SELECT lc.id, lc.title, lc.ig_id, ig.name AS ig_name, \
     (SELECT COUNT(*) FROM user_circle_link c WHERE c.circle_id = lc.id AND c.accepted = 1) AS members, \
     (SELECT COUNT(*) FROM circle_meeting_log m WHERE m.circle_id = lc.id AND m.meet_time >= ?) AS sessions, \
     (SELECT MAX(m.meet_time) FROM circle_meeting_log m WHERE m.circle_id = lc.id AND m.meet_time >= ?) AS last_meet \
     FROM learning_circle lc LEFT JOIN interest_group ig ON ig.id = lc.ig_id WHERE lc.org_id = ? ORDER BY lc.id";

/// Every circle of `college`, meetings counted since `since`.
///
/// # Errors
/// A failed query.
pub async fn health_rows(pool: &MySqlPool, college: &str, since: NaiveDateTime) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<Health> = sqlx::query_as(HEALTH).bind(since).bind(since).bind(college).fetch_all(pool).await?;
    Ok(rows.iter().map(Health::json).collect())
}

/// A circle created at the college, with its creator.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Created {
    /// The circle.
    pub id: String,
    /// Its title.
    pub title: String,
    /// When it was made.
    pub created_at: NaiveDateTime,
    /// Its creator.
    pub created_by: String,
    /// The creator's name.
    pub full_name: Option<String>,
    /// The creator's μID.
    pub muid: Option<String>,
}

impl Created {
    /// The item in Django's keys, with the creator's picture.
    ///
    /// ```
    /// use campus::college::circles::Created;
    /// let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(8, 0, 0).unwrap();
    /// let c = Created { id: "lc".into(), title: "Rust".into(), created_at: t, created_by: "u".into(), full_name: Some("Asha".into()), muid: Some("asha@mulearn".into()) };
    /// assert_eq!(
    ///     c.json(None).to_string(),
    ///     r#"{"id":"lc","type":"circle_created","title":"Rust created","description":"Rust was created","created_at":"2026-12-01T08:00:00+00:00","actor":{"id":"u","full_name":"Asha","muid":"asha@mulearn","profile_pic":null},"metadata":{"circle_id":"lc","circle_name":"Rust"}}"#
    /// );
    /// ```
    pub fn json(&self, picture: Option<&str>) -> Value {
        json!({
            "id": self.id,
            "type": "circle_created",
            "title": format!("{} created", self.title),
            "description": format!("{} was created", self.title),
            "created_at": py_isoformat_utc(self.created_at),
            "actor": { "id": self.created_by, "full_name": self.full_name, "muid": self.muid, "profile_pic": picture },
            "metadata": { "circle_id": self.id, "circle_name": self.title },
        })
    }
}

/// The recent activity query: the college, then the limit.
pub const RECENT: &str = "SELECT lc.id, lc.title, lc.created_at, lc.created_by, u.full_name, u.muid \
     FROM learning_circle lc LEFT JOIN `user` u ON u.id = lc.created_by WHERE lc.org_id = ? \
     ORDER BY lc.created_at DESC, lc.id LIMIT ?";

/// The `limit` newest circles of `college`, with their creators' pictures.
///
/// # Errors
/// A failed query.
pub async fn recent_rows(st: &CampusState, college: &str, limit: i64) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<Created> = sqlx::query_as(RECENT).bind(college).bind(limit).fetch_all(&st.core.pool).await?;
    let pics = st.core.media.urls(Picture::Profile, rows.iter().map(|r| r.created_by.clone()).collect()).await;
    Ok(rows.iter().zip(pics).map(|(r, pic)| r.json(pic.as_deref())).collect())
}

/// `GET circle-health/`.
pub async fn health(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let college = college_of(&st, &user).await?.ok_or_else(not_linked)?;
    let since = Utc::now().naive_utc() - Duration::days(period(raw.as_deref()).1);
    let data = health_rows(&st.core.pool, &college, since).await?;
    Ok(envelope::ok_with(&Message::general("Campus circle health fetched successfully"), &json!({ "data": data })))
}

/// `GET recent-activity/`.
pub async fn recent(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let college = college_of(&st, &user).await?.ok_or_else(not_linked)?;
    let limit = limit(raw.as_deref())?;
    let data = recent_rows(&st, &college, limit).await?;
    Ok(envelope::ok_with(&Message::general("Campus recent activity fetched successfully"), &json!({ "data": data })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queries_bind_what_their_callers_bind() {
        assert_eq!(HEALTH.matches('?').count(), 3);
        assert!(HEALTH.ends_with("WHERE lc.org_id = ? ORDER BY lc.id"));
        assert_eq!(RECENT.matches('?').count(), 2);
        assert!(RECENT.contains("ORDER BY lc.created_at DESC, lc.id LIMIT ?"));
    }

    #[test]
    fn a_huge_limit_is_the_maximum() {
        assert_eq!(limit(Some("limit=99999999999999999999999")).unwrap(), MAX_LIMIT);
        assert_eq!(limit(Some("limit=50")).unwrap(), 50);
        assert_eq!(limit(Some("limit=1")).unwrap(), 1);
    }
}
