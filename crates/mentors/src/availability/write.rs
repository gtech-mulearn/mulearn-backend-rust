//! Availability writes (Django `MentorAvailabilitySlotAPI.post`, `patch`,
//! `delete`, availability_views.py:58-147, and
//! `AvailabilitySlotCreateUpdateSerializer`, serializers.py:1528-1594).
//!
//! A slot for an interest group needs the mentor's grant on it, on create
//! and on change (W4-MEN-9, W4-MEN-18). Under the mentor's user row lock, an
//! active slot may not overlap another active slot of theirs on the same
//! weekday in the same zone over overlapping dates (W4-MEN-37).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::{NaiveDate, NaiveTime};
use platform::auth::AuthUser;
use platform::db::lock_user;
use platform::envelope::{ApiError, ApiResult, Message, ok_message, ok_with};
use platform::form::{Body, CharSpec, Errors, REQUIRED, boolean_field, date_field, integer_field, no_such_pk, pk_text};
use platform::py;
use platform::sql::{Arg, execute};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::{NOT_FOUND, Slot, drf_time, own};
use crate::model::Tier;
use crate::sessions::form::{general, keep, present};
use crate::sessions::store::new_id;
use crate::{MentorsState, access, scopes};

/// The keys of `AvailabilitySlotCreateUpdateSerializer`.
pub const KEYS: &[&str] =
    &["ig", "weekday", "start_time", "end_time", "timezone", "is_active", "valid_from", "valid_to"];

/// DRF's `TimeField` message.
pub const TIME_WRONG: &str = "Time has wrong format. Use one of these formats instead: hh:mm[:ss[.uuuuuu]].";
/// The refusal of a group the mentor does not mentor.
pub const NOT_ASSIGNED: &str = "You are not assigned as a mentor for this Interest Group.";
/// The refusal of an overlapping slot (W4-MEN-37).
pub const OVERLAP: &str = "This slot overlaps another of your active slots.";

/// Django's `parse_time`: `h:m`, `h:m:s` or `h:m:s.f` (one or two digits
/// each, up to six fraction digits kept).
///
/// ```
/// use mentors::availability::write::time_field;
/// use serde_json::json;
/// assert_eq!(time_field(&json!("9:05")).unwrap().to_string(), "09:05:00");
/// assert_eq!(time_field(&json!("09:05:30.25")).unwrap().to_string(), "09:05:30.250");
/// assert!(time_field(&json!("24:00")).is_err() && time_field(&json!("9")).is_err() && time_field(&json!(9)).is_err());
/// ```
///
/// # Errors
/// DRF's format message.
pub fn time_field(v: &Value) -> Result<NaiveTime, String> {
    let wrong = || TIME_WRONG.to_owned();
    let text = v.as_str().ok_or_else(wrong)?;
    let (clock, fraction) = match text.split_once(['.', ',']) {
        Some((c, f)) => (c, Some(f)),
        None => (text, None),
    };
    let parts: Vec<&str> = clock.split(':').collect();
    let num = |p: &str| (1..=2).contains(&p.len()).then(|| p.parse::<u32>().ok()).flatten();
    let (hour, minute, second) = match parts.as_slice() {
        [hh, mm] if fraction.is_none() => (num(hh), num(mm), Some(0)),
        [hh, mm, ss] => (num(hh), num(mm), num(ss)),
        _ => return Err(wrong()),
    };
    let micro = match fraction {
        None => Some(0),
        Some(digits) if (1..=12).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) => {
            let kept: String = digits.chars().take(6).collect();
            format!("{kept:0<6}").parse::<u32>().ok()
        }
        Some(_) => None,
    };
    match (hour, minute, second, micro) {
        (Some(hh), Some(mm), Some(ss), Some(us)) => NaiveTime::from_hms_micro_opt(hh, mm, ss, us).ok_or_else(wrong),
        _ => Err(wrong()),
    }
}

/// The slot fields as sent (outer `None`: not sent).
#[derive(Debug, Default)]
#[expect(clippy::option_option, reason = "absent, null or a value")]
struct Sent {
    ig: Option<Option<String>>,
    weekday: Option<i64>,
    start: Option<NaiveTime>,
    end: Option<NaiveTime>,
    timezone: Option<String>,
    active: Option<bool>,
    from: Option<Option<NaiveDate>>,
    to: Option<Option<NaiveDate>>,
}

fn required<T>(v: Result<Option<T>, String>, partial: bool) -> Result<Option<T>, String> {
    match v? {
        None if !partial => Err(REQUIRED.into()),
        v => Ok(v),
    }
}

fn read(body: &Body, partial: bool, e: &mut Errors) -> Sent {
    let ig = keep(e, "ig", body.get("ig").map(|v| pk_text(v, true)).transpose()).flatten();
    let weekday = keep(
        e,
        "weekday",
        required(present(body, "weekday", |v| integer_field(v, Some(-32768), Some(32767))), partial),
    )
    .flatten();
    let start = keep(e, "start_time", required(present(body, "start_time", time_field), partial)).flatten();
    let end = keep(e, "end_time", required(present(body, "end_time", time_field), partial)).flatten();
    let timezone = keep(
        e,
        "timezone",
        body.char("timezone", &CharSpec::text(64), false).and_then(|tz| match tz {
            Some(tz) if !platform::time::is_zone(&tz) => {
                Err("Enter a valid IANA timezone name (e.g. Asia/Kolkata).".into())
            }
            tz => Ok(tz),
        }),
    )
    .flatten();
    let active = keep(e, "is_active", present(body, "is_active", |v| boolean_field(v, false))).flatten().flatten();
    let from = keep(e, "valid_from", body.get("valid_from").map(date_field).transpose()).flatten();
    let to = keep(e, "valid_to", body.get("valid_to").map(date_field).transpose()).flatten();
    Sent { ig, weekday, start, end, timezone, active, from, to }
}

/// The view's group check (`request.data.get("ig")` when truthy): the
/// global scope or an IG grant on it, else Django's coded 403.
async fn may_use_group(conn: &mut MySqlConnection, body: &Body, me: &str) -> ApiResult<()> {
    let Some(ig) = body.truthy("ig").map(py::to_str) else { return Ok(()) };
    if scopes::holds(conn, me, Tier::Mentor, None).await? || scopes::holds(conn, me, Tier::Ig, Some(&ig)).await? {
        Ok(())
    } else {
        Err(ApiError::coded(403, NOT_ASSIGNED))
    }
}

/// The checks of `validate` and the overlap rule, on the slot as it would
/// be stored.
async fn checks(conn: &mut MySqlConnection, me: &str, id: &str, s: &Slot) -> ApiResult<()> {
    if s.start_time >= s.end_time {
        return Err(general("Start time must be before end time."));
    }
    if !(1..=7).contains(&s.weekday) {
        return Err(general("Weekday must be between 1 (Mon) and 7 (Sun)."));
    }
    if let (Some(f), Some(t)) = (s.valid_from, s.valid_to)
        && f > t
    {
        return Err(general("Valid from date must be before or equal to valid to date."));
    }
    let day = |d: Option<NaiveDate>| Arg::MaybeStr(d.map(|d| d.to_string()));
    let clashes: bool = platform::bind_args!(
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM mentor_availability_slot o WHERE o.mentor_user_id = ? AND o.is_active = 1 \
             AND o.id <> ? AND o.weekday = ? AND o.timezone = ? AND o.start_time < ? AND ? < o.end_time \
             AND (o.valid_from IS NULL OR ? IS NULL OR o.valid_from <= ?) \
             AND (o.valid_to IS NULL OR ? IS NULL OR ? <= o.valid_to))"
        ),
        vec![
            Arg::Str(me.to_owned()),
            Arg::Str(id.to_owned()),
            Arg::Int(s.weekday),
            Arg::Str(s.timezone.clone()),
            Arg::Str(drf_time(s.end_time)),
            Arg::Str(drf_time(s.start_time)),
            day(s.valid_to),
            day(s.valid_to),
            day(s.valid_from),
            day(s.valid_from),
        ]
    )
    .fetch_one(conn)
    .await?;
    if s.is_active && clashes {
        return Err(general(OVERLAP));
    }
    Ok(())
}

/// Applies `sent` over `slot`.
fn merge(slot: &mut Slot, sent: Sent) {
    if let Some(ig) = sent.ig {
        slot.ig_id = ig;
    }
    slot.weekday = sent.weekday.unwrap_or(slot.weekday);
    slot.start_time = sent.start.unwrap_or(slot.start_time);
    slot.end_time = sent.end.unwrap_or(slot.end_time);
    if let Some(tz) = sent.timezone {
        slot.timezone = tz;
    }
    slot.is_active = sent.active.unwrap_or(slot.is_active);
    slot.valid_from = sent.from.unwrap_or(slot.valid_from);
    slot.valid_to = sent.to.unwrap_or(slot.valid_to);
}

/// The serializer's answer.
fn answer(s: &Slot) -> Value {
    json!({
        "ig": s.ig_id,
        "weekday": s.weekday,
        "start_time": drf_time(s.start_time),
        "end_time": drf_time(s.end_time),
        "timezone": s.timezone,
        "is_active": s.is_active,
        "valid_from": crate::sessions::day(s.valid_from),
        "valid_to": crate::sessions::day(s.valid_to),
    })
}

/// Writes `s` (insert when `new`).
async fn store(conn: &mut MySqlConnection, s: &Slot, me: &str, new: bool) -> sqlx::Result<()> {
    let now = now_micros();
    let day = |d: Option<NaiveDate>| Arg::MaybeStr(d.map(|d| d.to_string()));
    let values = vec![
        Arg::MaybeStr(s.ig_id.clone()),
        Arg::Int(s.weekday),
        Arg::Str(drf_time(s.start_time)),
        Arg::Str(drf_time(s.end_time)),
        Arg::Str(s.timezone.clone()),
        Arg::Bool(s.is_active),
        day(s.valid_from),
        day(s.valid_to),
        Arg::Str(me.to_owned()),
        Arg::Time(now),
        Arg::Str(s.id.clone()),
    ];
    let sql = if new {
        "INSERT INTO mentor_availability_slot (ig_id, weekday, start_time, end_time, timezone, is_active, valid_from, \
         valid_to, updated_by, updated_at, id, mentor_user_id, created_by, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
    } else {
        "UPDATE mentor_availability_slot SET ig_id = ?, weekday = ?, start_time = ?, end_time = ?, timezone = ?, \
         is_active = ?, valid_from = ?, valid_to = ?, updated_by = ?, updated_at = ? WHERE id = ?"
    };
    let mut args = values;
    if new {
        args.extend([Arg::Str(me.to_owned()), Arg::Str(me.to_owned()), Arg::Time(now)]);
    }
    execute(conn, sql.to_owned(), args).await.map(|_| ())
}

/// The form, the group's existence, the checks and the write; the stored
/// slot.
async fn save(conn: &mut MySqlConnection, body: &Body, me: &str, mut slot: Slot, new: bool) -> ApiResult<Slot> {
    let mut e = Errors::default();
    let sent = read(body, !new, &mut e);
    if let Some(Some(ig)) = &sent.ig {
        let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM interest_group WHERE id = ?)")
            .bind(ig)
            .fetch_one(&mut *conn)
            .await?;
        if !known && !e.0.contains_key("ig") {
            let mut first = Errors::default();
            first.add("ig", no_such_pk(ig));
            first.0.extend(std::mem::take(&mut e.0));
            e = first;
        }
    }
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    merge(&mut slot, sent);
    checks(conn, me, &slot.id, &slot).await?;
    store(conn, &slot, me, new).await?;
    own(conn, &slot.id, me).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("lost slot")))
}

/// POST `availability/`.
///
/// # Errors
/// The gates, the group refusal, DRF's errors, the checks, or a failed write.
pub async fn create(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    if let Some(e) = body.shape_errors() {
        return Err(e.into_message_error());
    }
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let _held = lock_user(&mut tx, me).await?;
    may_use_group(&mut tx, &body, me).await?;
    crate::form::strict(&body, KEYS)?;
    let blank = Slot {
        id: new_id(),
        mentor_user_id: me.to_owned(),
        ig_id: None,
        ig_name: None,
        weekday: 0,
        start_time: NaiveTime::MIN,
        end_time: NaiveTime::MIN,
        timezone: "Asia/Kolkata".into(),
        is_active: true,
        valid_from: None,
        valid_to: None,
        created_at: now_micros(),
        updated_at: now_micros(),
    };
    let slot = save(&mut tx, &body, me, blank, true).await?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Availability slot created successfully."), &answer(&slot)))
}

/// PATCH `availability/{id}/`.
///
/// # Errors
/// The gates, Django's coded 404, the group refusal, DRF's errors, the
/// checks, or a failed write.
pub async fn update(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let _held = lock_user(&mut tx, me).await?;
    let slot = own(&mut tx, &id, me).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    crate::form::strict(&body, KEYS)?;
    may_use_group(&mut tx, &body, me).await?;
    let slot = save(&mut tx, &body, me, slot, false).await?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Availability slot updated successfully."), &answer(&slot)))
}

/// DELETE `availability/{id}/`: a hard delete.
///
/// # Errors
/// The gates, Django's coded 404, or a failed write.
pub async fn delete(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let done = sqlx::query("DELETE FROM mentor_availability_slot WHERE id = ? AND mentor_user_id = ?")
        .bind(&id)
        .bind(user.id())
        .execute(&st.core.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::coded(404, NOT_FOUND));
    }
    Ok(ok_message("Availability slot deleted successfully."))
}

#[cfg(test)]
mod tests {
    use platform::form::NULL;

    use super::*;

    #[test]
    fn times_follow_django_and_required_fields_are_named() {
        assert_eq!(time_field(&serde_json::json!("23:59:59")).unwrap(), NaiveTime::from_hms_opt(23, 59, 59).unwrap());
        assert!(time_field(&serde_json::json!("10:00.5")).is_err());
        assert!(time_field(&serde_json::json!("10:00:00.")).is_err());
        assert!(time_field(&serde_json::json!("100:00")).is_err());
        let body = crate::test_body(serde_json::json!({"timezone": "Mars/Base", "is_active": null}));
        let mut e = Errors::default();
        let sent = read(&body, false, &mut e);
        assert_eq!(e.0.keys().collect::<Vec<_>>(), ["weekday", "start_time", "end_time", "timezone", "is_active"]);
        assert_eq!(e.0["is_active"], serde_json::json!([NULL]));
        assert!(sent.weekday.is_none());
        let mut e = Errors::default();
        read(&crate::test_body(serde_json::json!({})), true, &mut e);
        assert!(e.is_empty());
    }
}
