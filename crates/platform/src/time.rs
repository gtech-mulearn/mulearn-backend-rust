//! Datetime text in the two formats the Django API sends.
//!
//! MySQL `DATETIME` columns hold naive UTC (Django `USE_TZ = True`).

use std::fmt::Write as _;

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

/// The date in India (UTC+05:30, no daylight saving) at the UTC time `now`:
/// Django's `DateTimeUtils.get_ist_today`.
///
/// ```
/// let at = |h, m| chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap().and_hms_opt(h, m, 0).unwrap();
/// assert_eq!(platform::time::ist_date(at(18, 29)).to_string(), "2026-12-20");
/// assert_eq!(platform::time::ist_date(at(18, 30)).to_string(), "2026-12-21");
/// ```
pub fn ist_date(now: NaiveDateTime) -> chrono::NaiveDate {
    (now + chrono::Duration::minutes(330)).date()
}

/// `t` without its fraction: Django's `DateTimeUtils.format_time`, which its
/// `get_current_utc_time` applies. A column written from that value holds
/// the second Django truncated to, where MySQL would round a fraction.
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_micro_opt(10, 20, 30, 900_000).unwrap();
/// assert_eq!(platform::time::whole_second(t).to_string(), "2026-01-05 10:20:30");
/// ```
pub fn whole_second(t: NaiveDateTime) -> NaiveDateTime {
    t.with_nanosecond(0).unwrap_or(t)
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
    ymd(text, true)
}

/// Django's `parse_date` on `YYYY-MM-DD` text, as DRF's `DateField` and the
/// event filters read it: exactly four year digits, a month and a day of one
/// or two digits, nothing before or after; `None` for an impossible date
/// (Python's years start at 1).
///
/// ```
/// use platform::time::parse_date;
/// assert_eq!(parse_date("2026-1-5").map(|d| d.to_string()).as_deref(), Some("2026-01-05"));
/// assert_eq!(parse_date("2026-02-30"), None);
/// assert_eq!(parse_date("2026-01- 5"), None);
/// assert_eq!(parse_date("26-01-05"), None);
/// assert_eq!(parse_date("0000-01-05"), None);
/// assert_eq!(parse_date("2026-01-05T00:00"), None);
/// ```
pub fn parse_date(text: &str) -> Option<NaiveDate> {
    ymd(text, false)
}

/// `YYYY-M[M]-D[D]`; with `spaced_day`, also strptime's `" 5"` day.
fn ymd(text: &str, spaced_day: bool) -> Option<NaiveDate> {
    let mut parts = text.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    let digits = |s: &str, lo: usize, hi: usize| (lo..=hi).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let d =
        if spaced_day { d.strip_prefix(' ').filter(|rest| rest.len() == 1 && rest != &"0").unwrap_or(d) } else { d };
    if parts.next().is_some() || !digits(y, 4, 4) || !digits(m, 1, 2) || !digits(d, 1, 2) {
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

/// Python `aware_utc_datetime.isoformat()`: [`py_isoformat`] with `+00:00`,
/// as a snapshot written with `value.isoformat()` reads.
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_micro_opt(10, 20, 30, 7).unwrap();
/// assert_eq!(platform::time::py_isoformat_utc(t), "2026-01-05T10:20:30.000007+00:00");
/// ```
pub fn py_isoformat_utc(t: NaiveDateTime) -> String {
    format!("{}+00:00", py_isoformat(t))
}

/// Python `aware.isoformat()` for wall time `t` at `offset_us` east of UTC
/// (`_format_offset`: seconds and microseconds only when non-zero).
///
/// ```
/// use platform::time::py_isoformat_offset;
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(10, 20, 30).unwrap();
/// assert_eq!(py_isoformat_offset(t, 19_800_000_000), "2026-01-05T10:20:30+05:30");
/// assert_eq!(py_isoformat_offset(t, -3_600_000_000 - 5_000_000), "2026-01-05T10:20:30-01:00:05");
/// assert_eq!(py_isoformat_offset(t, 0), "2026-01-05T10:20:30+00:00");
/// ```
pub fn py_isoformat_offset(t: NaiveDateTime, offset_us: i64) -> String {
    let sign = if offset_us < 0 { '-' } else { '+' };
    let off = offset_us.unsigned_abs();
    let (secs, micros) = (off / 1_000_000, off % 1_000_000);
    let mut s = format!("{}{sign}{:02}:{:02}", py_isoformat(t), secs / 3600, secs % 3600 / 60);
    if secs % 60 != 0 || micros != 0 {
        let _ = write!(s, ":{:02}", secs % 60);
        if micros != 0 {
            let _ = write!(s, ".{micros:06}");
        }
    }
    s
}

/// DRF's encoding of an aware datetime: [`py_isoformat_offset`], with `Z`
/// for UTC.
///
/// ```
/// let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(10, 20, 30).unwrap();
/// assert_eq!(platform::time::drf_aware(t, 0), "2026-01-05T10:20:30Z");
/// assert_eq!(platform::time::drf_aware(t, 19_800_000_000), "2026-01-05T10:20:30+05:30");
/// ```
pub fn drf_aware(t: NaiveDateTime, offset_us: i64) -> String {
    let s = py_isoformat_offset(t, offset_us);
    match s.strip_suffix("+00:00") {
        Some(head) => format!("{head}Z"),
        None => s,
    }
}

/// An IANA zone name exactly as the zone database spells it (Python
/// `ZoneInfo(name).key == name`): `Asia/Kolkata`, `UTC`, but not `asia/kolkata`
/// or `Mars/Base`.
///
/// ```
/// use platform::time::is_zone;
/// assert!(is_zone("Asia/Kolkata") && is_zone("UTC") && is_zone("Asia/Calcutta"));
/// assert!(!is_zone("asia/kolkata") && !is_zone("") && !is_zone("Mars/Base") && !is_zone("../etc"));
/// ```
pub fn is_zone(name: &str) -> bool {
    name.parse::<chrono_tz::Tz>().is_ok()
}
