//! Datetime text in the two formats the Django API sends.
//!
//! MySQL `DATETIME` columns hold naive UTC (Django `USE_TZ = True`).

use chrono::{NaiveDate, NaiveDateTime, Timelike};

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

/// Django's `timezone.now()` as a naive UTC value, to the microsecond: what a
/// write stores and what its answer shows (MySQL rounds it to the second).
///
/// ```
/// use chrono::Timelike;
/// assert_eq!(platform::time::now_micros().nanosecond() % 1000, 0);
/// ```
pub fn now_micros() -> NaiveDateTime {
    let now = chrono::Utc::now().naive_utc();
    now.with_nanosecond(now.nanosecond() / 1000 * 1000).unwrap_or(now)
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

/// Python `datetime.strptime(text, "%Y-%m-%d").date()`: exactly four year
/// digits (`0001`–`9999`), a month of one or two digits (`1`–`12`), a day of
/// one or two digits or a space and a digit, nothing before or after; `None`
/// for an impossible date.
///
/// ```
/// use platform::time::strptime_ymd;
/// assert_eq!(strptime_ymd("2026-1-5").map(|d| d.to_string()).as_deref(), Some("2026-01-05"));
/// assert_eq!(strptime_ymd("2026-01- 5").map(|d| d.to_string()).as_deref(), Some("2026-01-05"));
/// assert_eq!(strptime_ymd("2026-02-30"), None);
/// assert_eq!(strptime_ymd("2026-13-01"), None);
/// assert_eq!(strptime_ymd("2026-01-05 "), None);
/// assert_eq!(strptime_ymd("026-01-05"), None);
/// assert_eq!(strptime_ymd("0000-01-05"), None); // Python's years start at 1
/// assert_eq!(strptime_ymd("0001-01-05").map(|d| d.to_string()).as_deref(), Some("0001-01-05"));
/// ```
pub fn strptime_ymd(text: &str) -> Option<NaiveDate> {
    let mut parts = text.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let d = d.strip_prefix(' ').filter(|rest| rest.len() == 1 && rest != &"0").unwrap_or(d);
    let ok = parts.next().is_none()
        && y.len() == 4
        && digits(y)
        && (1..=2).contains(&m.len())
        && digits(m)
        && (1..=2).contains(&d.len())
        && digits(d);
    if !ok {
        return None;
    }
    let year: i32 = y.parse().ok().filter(|y| *y >= 1)?;
    NaiveDate::from_ymd_opt(year, m.parse().ok()?, d.parse().ok()?)
}

/// Python `naive_datetime.isoformat()`, as DRF's JSON encoder writes a
/// datetime read through a raw cursor: `T` separator, no zone,
/// microseconds only when non-zero.
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(10, 20, 30).unwrap();
/// assert_eq!(platform::time::py_isoformat(t), "2026-01-05T10:20:30");
/// ```
pub fn py_isoformat(t: NaiveDateTime) -> String {
    if t.nanosecond() / 1000 == 0 {
        t.format("%Y-%m-%dT%H:%M:%S").to_string()
    } else {
        t.format("%Y-%m-%dT%H:%M:%S%.6f").to_string()
    }
}
