//! Datetime text in the two formats the Django API sends.
//!
//! MySQL `DATETIME` columns hold naive UTC (Django `USE_TZ = True`).

use chrono::{NaiveDateTime, Timelike};

/// DRF `DateTimeField` output: ISO 8601 with `Z`, microseconds only when non-zero.
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(10, 20, 30).unwrap();
/// assert_eq!(platform::time::drf_datetime(t), "2026-01-05T10:20:30Z");
/// ```
pub fn drf_datetime(t: NaiveDateTime) -> String {
    if t.nanosecond() / 1000 == 0 {
        t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
    } else {
        t.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
    }
}

/// Python `str(aware_datetime)`: space separator and `+00:00`.
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_micro_opt(10, 20, 30, 5).unwrap();
/// assert_eq!(platform::time::py_str_datetime(t), "2026-01-05 10:20:30.000005+00:00");
/// ```
pub fn py_str_datetime(t: NaiveDateTime) -> String {
    if t.nanosecond() / 1000 == 0 {
        t.format("%Y-%m-%d %H:%M:%S+00:00").to_string()
    } else {
        t.format("%Y-%m-%d %H:%M:%S%.6f+00:00").to_string()
    }
}

/// The current UTC month as a half-open range `[start, next_start)`.
///
/// ```
/// let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 17).unwrap().and_hms_opt(8, 0, 0).unwrap();
/// let (a, b) = platform::time::month_range(now);
/// assert_eq!((a.to_string(), b.to_string()), ("2026-12-01 00:00:00".into(), "2027-01-01 00:00:00".into()));
/// ```
pub fn month_range(now: NaiveDateTime) -> (NaiveDateTime, NaiveDateTime) {
    use chrono::Datelike;
    let start = now.date().with_day(1).expect("day 1 exists").and_hms_opt(0, 0, 0).expect("midnight");
    let (y, m) = if start.month() == 12 { (start.year() + 1, 1) } else { (start.year(), start.month() + 1) };
    let next = chrono::NaiveDate::from_ymd_opt(y, m, 1).expect("valid month").and_hms_opt(0, 0, 0).expect("midnight");
    (start, next)
}
