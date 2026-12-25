//! Meeting times, all naive UTC (ADR 0026): started and ended
//! (`meeting_is_started`, `meeting_is_ended`, ser:7-28), the RSVP cutoff
//! (views:478-483), the next date of a recurring meeting (ser:148-166),
//! the time in a notification (views:350) and the join code
//! (`generate_code`, utils/utils.py:805-808).
//!
//! An end time saturates at MySQL's `DATETIME` range (W4-LC-20).

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};
use rand::Rng;

/// The last time a `DATETIME` holds.
pub fn latest() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(9999, 12, 31).and_then(|d| d.and_hms_opt(23, 59, 59)).unwrap_or(NaiveDateTime::MAX)
}

/// The first time a `DATETIME` holds.
pub fn earliest() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(1000, 1, 1).and_then(|d| d.and_hms_opt(0, 0, 0)).unwrap_or(NaiveDateTime::MIN)
}

/// The meeting's end, `meet_time` plus `duration` hours, kept inside the
/// `DATETIME` range.
///
/// ```
/// use circles::meetings::time::{ends, latest};
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(10, 0, 0).unwrap();
/// assert_eq!(ends(t, 2).to_string(), "2026-01-01 12:00:00");
/// assert_eq!(ends(t, i32::MAX), latest());
/// assert_eq!(ends(t, i32::MIN).to_string(), "1000-01-01 00:00:00");
/// ```
pub fn ends(meet_time: NaiveDateTime, duration: i32) -> NaiveDateTime {
    match meet_time.checked_add_signed(Duration::hours(i64::from(duration))) {
        Some(t) if t > latest() => latest(),
        Some(t) if t < earliest() => earliest(),
        Some(t) => t,
        None if duration > 0 => latest(),
        None => earliest(),
    }
}

/// [`ends`] in SQL for the meeting `m` (MySQL's `DATE_ADD` gives NULL out
/// of range).
pub const ENDS_AT: &str = "COALESCE(DATE_ADD(m.meet_time, INTERVAL m.duration HOUR), \
                           IF(m.duration > 0, TIMESTAMP('9999-12-31 23:59:59'), TIMESTAMP('1000-01-01 00:00:00')))";

/// Started: the start is not after `now`.
///
/// ```
/// use circles::meetings::time::started;
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(10, 0, 0).unwrap();
/// assert!(started(t, t));
/// assert!(!started(t, t - chrono::Duration::seconds(1)));
/// ```
pub fn started(meet_time: NaiveDateTime, now: NaiveDateTime) -> bool {
    meet_time <= now
}

/// Ended: the end is not after `now`.
///
/// ```
/// use circles::meetings::time::ended;
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(10, 0, 0).unwrap();
/// let h = chrono::Duration::hours(1);
/// assert!(ended(t, 1, t + h));
/// assert!(!ended(t, 1, t + h - chrono::Duration::seconds(1)));
/// assert!(!ended(t, i32::MAX, t + h));
/// ```
pub fn ended(meet_time: NaiveDateTime, duration: i32, now: NaiveDateTime) -> bool {
    ends(meet_time, duration) <= now
}

/// An RSVP may be withdrawn until 30 minutes before the start.
///
/// ```
/// use circles::meetings::time::rsvp_open;
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(10, 0, 0).unwrap();
/// let m = chrono::Duration::minutes(30);
/// assert!(rsvp_open(t, t - m - chrono::Duration::seconds(1)));
/// assert!(!rsvp_open(t, t - m));
/// ```
pub fn rsvp_open(meet_time: NaiveDateTime, now: NaiveDateTime) -> bool {
    meet_time.checked_sub_signed(Duration::minutes(30)).is_some_and(|cutoff| now < cutoff)
}

/// The next date after `today` that falls on ISO weekday `target` (1 is
/// Monday): next week when today is that day. `None` for a day outside
/// 1-7 (Django answered 500 on a missing one).
///
/// ```
/// use circles::meetings::time::next_weekday;
/// let fri = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
/// assert_eq!(next_weekday(fri, 1).unwrap().to_string(), "2026-12-28");
/// assert_eq!(next_weekday(fri, 5).unwrap().to_string(), "2027-01-01");
/// assert_eq!(next_weekday(fri, 6).unwrap().to_string(), "2026-12-26");
/// assert_eq!(next_weekday(fri, 8), None);
/// ```
pub fn next_weekday(today: NaiveDate, target: i32) -> Option<NaiveDate> {
    if !(1..=7).contains(&target) {
        return None;
    }
    let weekday = i32::try_from(today.weekday().number_from_monday()).ok()?;
    let days = (target - weekday - 1).rem_euclid(7) + 1;
    today.checked_add_signed(Duration::days(i64::from(days)))
}

/// Day `target` of this month, or of the next one when today is on or
/// past it. `None` when that month has no such day (Django: 500).
///
/// ```
/// use circles::meetings::time::next_month_day;
/// let d = |y, m, day| chrono::NaiveDate::from_ymd_opt(y, m, day).unwrap();
/// assert_eq!(next_month_day(d(2026, 12, 25), 28), Some(d(2026, 12, 28)));
/// assert_eq!(next_month_day(d(2026, 12, 25), 25), Some(d(2027, 1, 25)));
/// assert_eq!(next_month_day(d(2026, 1, 31), 30), None);
/// assert_eq!(next_month_day(d(2026, 1, 5), 0), None);
/// ```
pub fn next_month_day(today: NaiveDate, target: i32) -> Option<NaiveDate> {
    let day = u32::try_from(target).ok().filter(|d| *d >= 1)?;
    let (mut year, mut month) = (today.year(), today.month());
    if today.day() >= day {
        month += 1;
        if month > 12 {
            month = 1;
            year += 1;
        }
    }
    NaiveDate::from_ymd_opt(year, month, day)
}

/// The meeting time in a notification: `25 Dec 2026, 04:30 PM`.
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(16, 30, 0).unwrap();
/// assert_eq!(circles::meetings::time::notice_time(t), "25 Dec 2026, 04:30 PM");
/// ```
pub fn notice_time(t: NaiveDateTime) -> String {
    t.format("%d %b %Y, %I:%M %p").to_string()
}

/// The characters of a join code.
const CODE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// A fresh 6-character join code.
///
/// ```
/// let c = circles::meetings::time::code();
/// assert_eq!(c.len(), 6);
/// assert!(c.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()));
/// ```
pub fn code() -> String {
    let mut rng = rand::rng();
    (0..6).map(|_| char::from(CODE[rng.random_range(0..CODE.len())])).collect()
}

/// Whether a typed code is the meeting's, case aside (W4-LC-13: Django
/// compared exactly, against an upper-case code).
///
/// ```
/// use circles::meetings::time::same_code;
/// assert!(same_code("ab12cd", "AB12CD"));
/// assert!(!same_code("AB12CE", "AB12CD"));
/// ```
pub fn same_code(typed: &str, code: &str) -> bool {
    typed.to_lowercase() == code.to_lowercase()
}
