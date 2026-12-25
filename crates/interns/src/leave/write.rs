//! `POST leave/` (Django `leave/leave_views.py` `InternLeaveRequestAPI.post`,
//! `leave/serializers.py` `InternLeaveRequestSerializer`).
//!
//! `duration_days` is the server's `end − start + 1` whatever the body sends
//! (F-Q6, W4-INT-6). The overlap check runs with the user row locked, so two
//! parallel requests cannot both pass it (W4-INT-22). "Today" is the UTC
//! date, as on Django (W4-INT-17).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::{Duration, NaiveDate};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::db::{NO_USER, lock_user};
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, CharSpec, Errors, NULL, REQUIRED, date_field};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::form::choice;
use crate::member::{self, Link};
use crate::model::{self, LEAVE_TYPES, NOT_ACTIVE, PENDING};
use crate::timesheets::form::field_error;
use crate::{InternsState, access};

/// The body keys, in Django's field order.
pub const FIELDS: [&str; 5] = ["leave_type", "start_date", "end_date", "reason", "duration_days"];
/// The longest single request, in days.
pub const MAX_DAYS: i64 = 30;
/// How far back a request may start, in days.
pub const MAX_PAST: i64 = 30;
/// How far ahead a request may end, in days.
pub const MAX_FUTURE: i64 = 90;

/// A valid body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// One of [`LEAVE_TYPES`].
    pub leave_type: String,
    /// First day.
    pub start_date: NaiveDate,
    /// Last day.
    pub end_date: NaiveDate,
    /// Why.
    pub reason: String,
}

impl Request {
    /// The days the request covers, both ends included.
    pub fn days(&self) -> i64 {
        (self.end_date - self.start_date).num_days() + 1
    }
}

fn date(body: &Body, key: &str, e: &mut Errors) -> Option<NaiveDate> {
    match body.get(key) {
        None => e.add(key, REQUIRED),
        Some(Value::Null) => e.add(key, NULL),
        Some(v) => match date_field(v) {
            Ok(d) => return d,
            Err(m) => e.add(key, m),
        },
    }
    None
}

/// The body's fields, valid (DRF's field pass).
///
/// # Errors
/// The unknown keys, else every field's errors.
pub fn read(body: &Body) -> Result<Request, Errors> {
    if let Some(e) = body.unknown_fields(&FIELDS) {
        return Err(e);
    }
    let mut e = Errors::default();
    let leave_type = match body.get("leave_type") {
        None => Err(REQUIRED.to_owned()),
        Some(v) => choice(v, &LEAVE_TYPES),
    }
    .map_err(|m| e.add("leave_type", m))
    .ok();
    let start_date = date(body, "start_date", &mut e);
    let end_date = date(body, "end_date", &mut e);
    let reason = body
        .char("reason", &CharSpec { max_length: None, ..CharSpec::text(0) }, true)
        .map_err(|m| e.add("reason", m))
        .ok()
        .flatten();
    match (leave_type, start_date, end_date, reason) {
        (Some(leave_type), Some(start_date), Some(end_date), Some(reason)) if e.is_empty() => {
            Ok(Request { leave_type, start_date, end_date, reason })
        }
        _ => Err(e),
    }
}

/// The date rules of `validate()` that need no database, in Django's order,
/// for a member whose current row is `link`. `today` is the UTC date.
///
/// ```
/// use interns::leave::write::{Request, date_error};
/// let d = |m, n| chrono::NaiveDate::from_ymd_opt(2026, m, n).unwrap();
/// let r = |a, b| Request { leave_type: "SICK".into(), start_date: a, end_date: b, reason: "flu".into() };
/// assert_eq!(date_error(&r(d(3, 9), d(3, 8)), d(12, 31), d(3, 1)).unwrap().0, "start_date");
/// assert_eq!(date_error(&r(d(1, 1), d(1, 2)), d(12, 31), d(3, 1)).unwrap().1,
///     "Leave cannot be requested more than 30 days in the past.");
/// assert_eq!(date_error(&r(d(3, 1), d(3, 31)), d(12, 31), d(3, 1)).unwrap().1,
///     "A single leave request cannot exceed 30 consecutive days.");
/// assert_eq!(date_error(&r(d(3, 1), d(3, 30)), d(12, 31), d(3, 1)), None);
/// assert_eq!(date_error(&r(d(3, 1), d(3, 2)), d(3, 1), d(3, 1)).unwrap().1,
///     "Leave can't go past the end of your internship (01 Mar 2026).");
/// ```
pub fn date_error(r: &Request, tenure_end: NaiveDate, today: NaiveDate) -> Option<(&'static str, String)> {
    if r.end_date > tenure_end {
        return Some((
            "end_date",
            format!("Leave can't go past the end of your internship ({}).", model::day(tenure_end)),
        ));
    }
    if r.start_date > r.end_date {
        return Some(("start_date", "Start date must be before or equal to end date.".into()));
    }
    if r.start_date < today - Duration::days(MAX_PAST) {
        return Some(("start_date", format!("Leave cannot be requested more than {MAX_PAST} days in the past.")));
    }
    if r.end_date > today + Duration::days(MAX_FUTURE) {
        return Some(("end_date", format!("Leave cannot be requested more than {MAX_FUTURE} days in the future.")));
    }
    if r.days() > MAX_DAYS {
        return Some(("end_date", format!("A single leave request cannot exceed {MAX_DAYS} consecutive days.")));
    }
    None
}

/// `validate()`: the member's row, or the first broken rule as
/// `serializer.errors`.
async fn validate(conn: &mut MySqlConnection, st: &InternsState, me: &str, r: &Request) -> ApiResult<Link> {
    let link = member::current(conn, me).await?;
    if let Some(error) = member::working_error(link.as_ref(), st.ist_today()) {
        let text =
            if error == NOT_ACTIVE { "You must be an active intern to request leave.".to_owned() } else { error };
        return Err(field_error("non_field_errors", text).into_response_error());
    }
    let Some(link) = link else { return Err(ApiError::bad(NOT_ACTIVE)) };
    if r.start_date < link.join_date && member::covering_team(conn, me, r.start_date).await?.is_none() {
        return Err(field_error("start_date", "You weren't in the program on that date.").into_response_error());
    }
    if let Some((field, text)) = date_error(r, link.end_date, st.utc_today()) {
        return Err(field_error(field, text).into_response_error());
    }
    let overlaps: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM intern_leave_request WHERE user_id = ? AND status IN ('PENDING', 'APPROVED') \
         AND start_date <= ? AND end_date >= ?)",
    )
    .bind(me)
    .bind(r.end_date)
    .bind(r.start_date)
    .fetch_one(&mut *conn)
    .await?;
    if overlaps {
        return Err(field_error(
            "date_range",
            "You already have a pending or approved leave request during this period.",
        )
        .into_response_error());
    }
    Ok(link)
}

/// `POST leave/`: a leave request for the caller's current team.
pub async fn create(
    State(st): State<InternsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::intern(&st, &user).await?;
    let me = user.id();
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let r = read(&body).map_err(Errors::into_response_error)?;
    let mut tx = st.core.pool.begin().await?;
    if !lock_user(&mut tx, me).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let link = validate(&mut tx, &st, me, &r).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = st.now();
    sqlx::query(
        "INSERT INTO intern_leave_request (id, user_id, team_id, leave_type, start_date, end_date, duration_days, reason, \
         status, reviewed_by, reviewed_at, review_note, created_at, updated_at, created_by, updated_by) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(me)
    .bind(&link.team_id)
    .bind(&r.leave_type)
    .bind(r.start_date)
    .bind(r.end_date)
    .bind(r.days())
    .bind(&r.reason)
    .bind(PENDING)
    .bind(now)
    .bind(now)
    .bind(me)
    .bind(me)
    .execute(&mut *tx)
    .await?;
    let new_data = json!({
        "leave_type": r.leave_type,
        "start_date": r.start_date.to_string(),
        "end_date": r.end_date.to_string(),
        "reason": r.reason,
        "duration_days": r.days(),
    });
    let entry = Entry {
        action: Action::InternLeaveRequest,
        actor_id: me,
        subject_id: Some(me),
        ig_id: None,
        entity_name: "intern_leave_request",
        entity_id: &id,
        old_data: None,
        new_data: Some(new_data),
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    Ok(ok_message("Leave request submitted successfully."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: &Value) -> Body {
        Body::from_json(v.as_object().unwrap().clone())
    }

    #[test]
    fn fields_follow_drf() {
        let e = read(&body(&json!({}))).unwrap_err();
        assert_eq!(
            Value::Object(e.0).as_object().unwrap().keys().collect::<Vec<_>>(),
            ["leave_type", "start_date", "end_date", "reason"]
        );
        let e = read(&body(&json!({"leave_type": "VACATION", "start_date": null, "end_date": "x", "reason": " "})))
            .unwrap_err();
        assert_eq!(Value::Object(e.0.clone())["leave_type"][0], "\"VACATION\" is not a valid choice.");
        assert_eq!(Value::Object(e.0.clone())["start_date"][0], NULL);
        assert_eq!(Value::Object(e.0)["reason"][0], "This field may not be blank.");
        let e = read(&body(&json!({"leave_type": "SICK", "user_id": "x"}))).unwrap_err();
        assert_eq!(Value::Object(e.0), json!({"user_id": ["Unknown field."]}));
    }

    #[test]
    fn duration_is_the_servers() {
        let r = read(&body(&json!({"leave_type": "WFH", "start_date": "2026-03-01", "end_date": "2026-03-03",
            "reason": " home ", "duration_days": -40})))
        .unwrap();
        assert_eq!((r.days(), r.reason.as_str()), (3, "home"));
    }

    #[test]
    fn the_future_limit_counts_from_today() {
        let d = |m, n| NaiveDate::from_ymd_opt(2026, m, n).unwrap();
        let r = Request { leave_type: "SICK".into(), start_date: d(5, 30), end_date: d(5, 31), reason: "x".into() };
        assert_eq!(
            date_error(&r, d(12, 31), d(3, 1)).unwrap().1,
            "Leave cannot be requested more than 90 days in the future."
        );
        assert_eq!(date_error(&r, d(12, 31), d(3, 2)), None);
    }
}
