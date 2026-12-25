//! A mentor's availability slots (Django `MentorAvailabilitySlotAPI`,
//! availability_views.py:12-147, `AvailabilitySlotSerializer`,
//! serializers.py:1507-1526): the list and one slot here, the writes in
//! [`write`].
//!
//! `PATCH` and `DELETE availability/` and `POST availability/{id}/` always
//! failed on Django and are not served (405, W4-MEN-1).

pub mod write;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::{MentorsState, access};

/// Django's text for a slot that is not the caller's.
pub const NOT_FOUND: &str = "Availability slot not found.";

/// The slot columns, with the group's name.
pub const SELECT: &str = "SELECT s.id, s.mentor_user_id, s.ig_id, ig.name AS ig_name, CAST(s.weekday AS SIGNED) AS weekday, \
     s.start_time, s.end_time, s.timezone, s.is_active = 1 AS is_active, s.valid_from, s.valid_to, s.created_at, \
     s.updated_at FROM mentor_availability_slot s LEFT JOIN interest_group ig ON ig.id = s.ig_id";

/// One slot.
#[derive(Debug, sqlx::FromRow)]
pub struct Slot {
    /// Id.
    pub id: String,
    /// The mentor.
    pub mentor_user_id: String,
    /// The interest group, if the slot is for one.
    pub ig_id: Option<String>,
    /// Its name.
    pub ig_name: Option<String>,
    /// 1 (Monday) to 7 (Sunday).
    pub weekday: i64,
    /// From.
    pub start_time: NaiveTime,
    /// To.
    pub end_time: NaiveTime,
    /// IANA zone.
    pub timezone: String,
    /// Offered.
    pub is_active: bool,
    /// First day.
    pub valid_from: Option<NaiveDate>,
    /// Last day.
    pub valid_to: Option<NaiveDate>,
    /// Created.
    pub created_at: NaiveDateTime,
    /// Updated.
    pub updated_at: NaiveDateTime,
}

/// DRF's `TimeField` text.
///
/// ```
/// use chrono::NaiveTime;
/// assert_eq!(mentors::availability::drf_time(NaiveTime::from_hms_opt(9, 5, 0).unwrap()), "09:05:00");
/// assert_eq!(mentors::availability::drf_time(NaiveTime::from_hms_micro_opt(9, 5, 0, 5).unwrap()), "09:05:00.000005");
/// ```
pub fn drf_time(t: NaiveTime) -> String {
    t.format("%H:%M:%S%.f").to_string()
}

impl Slot {
    /// `AvailabilitySlotSerializer`; `ig_name` is left out for a slot with
    /// no group, as DRF skips a missing source.
    pub fn json(&self) -> Value {
        let mut row = json!({
            "id": self.id,
            "mentor_user_id": self.mentor_user_id,
            "ig_id": self.ig_id,
            "ig_name": self.ig_name,
            "weekday": self.weekday,
            "start_time": drf_time(self.start_time),
            "end_time": drf_time(self.end_time),
            "timezone": self.timezone,
            "is_active": self.is_active,
            "valid_from": crate::sessions::day(self.valid_from),
            "valid_to": crate::sessions::day(self.valid_to),
            "created_at": drf_datetime(self.created_at),
            "updated_at": drf_datetime(self.updated_at),
        });
        if self.ig_id.is_none()
            && let Value::Object(map) = &mut row
        {
            map.shift_remove("ig_name");
        }
        row
    }
}

/// The list's filter: the caller's slots, `ig_id`, `is_active` (`true`
/// ignoring case, anything else false) and the search box (group name).
///
/// ```
/// let w = mentors::availability::filter("m", Some("is_active=TRUE&ig_id=g"));
/// assert!(w.sql().contains("s.ig_id = ?") && w.sql().contains("s.is_active = ?"));
/// assert_eq!(w.args().len(), 3);
/// ```
pub fn filter(user_id: &str, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("s.mentor_user_id = ?", [Arg::Str(user_id.to_owned())]);
    if let Some(ig) = query_last(raw, "ig_id").filter(|v| !v.is_empty()) {
        w.and("s.ig_id = ?", [Arg::Str(ig)]);
    }
    if let Some(active) = query_last(raw, "is_active") {
        w.and("s.is_active = ?", [Arg::Bool(active.eq_ignore_ascii_case("true"))]);
    }
    w.search(&["ig.name"], PageQuery::parse(raw).search.as_deref());
    w
}

/// GET `availability/`.
///
/// # Errors
/// 403 without the Mentor role, or a failed query.
pub async fn list(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let w = filter(user.id(), raw.as_deref());
    let list = List {
        count_from: "FROM mentor_availability_slot s LEFT JOIN interest_group ig ON ig.id = s.ig_id",
        select: SELECT,
        sort: SortMap(&[
            ("weekday", &["s.weekday"]),
            ("start_time", &["s.start_time"]),
            ("created_at", &["s.created_at"]),
        ]),
        tiebreak: "s.id",
        default_order: "s.id ASC",
    };
    let page = list.fetch::<Slot>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Slot::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The caller's slot `id`.
///
/// # Errors
/// A failed query.
pub async fn own(conn: &mut sqlx::MySqlConnection, id: &str, user_id: &str) -> sqlx::Result<Option<Slot>> {
    let sql = format!("{SELECT} WHERE s.id = ? AND s.mentor_user_id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).bind(user_id).fetch_optional(conn).await
}

/// GET `availability/{id}/`.
///
/// # Errors
/// 403 without the Mentor role, Django's coded 404, or a failed query.
pub async fn detail(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let slot = own(&mut conn, &id, user.id()).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    Ok(ok(&slot.json()))
}
