//! Django 4.2's `django.utils.dateparse` as it runs on Python 3.10 (the
//! production image), for query filters that take an ISO date or datetime.
//!
//! [`parse_datetime`] first tries Python 3.10's `datetime.fromisoformat`,
//! then Django's `datetime_re`; [`parse_date`] tries `date.fromisoformat`,
//! then `date_re`. Values come back as naive UTC (`USE_TZ`, `TIME_ZONE =
//! "UTC"`). Where Django raises (an impossible date or time, an offset of
//! 24 hours or more, a result outside years 1–9999), these return `None`:
//! the caller drops the filter instead of answering 500.
//!
//! Python's regex `\d` also matches non-ASCII digits; only ASCII digits are
//! read here, so such text is unparseable.

use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};

use crate::py;

/// Fields read from the text, before the time zone is applied.
struct Parts {
    date: (i32, u32, u32),
    time: (u32, u32, u32, u32),
    /// Offset east of UTC, in microseconds; `None` for a naive value.
    offset_us: Option<i64>,
}

/// Django's `parse_datetime(text)` as naive UTC; `None` when Django returns
/// `None` or raises.
///
/// ```
/// use platform::dateparse::parse_datetime;
/// let t = |s: &str| parse_datetime(s).map(|t| t.to_string());
/// assert_eq!(t("2026-08-14").as_deref(), Some("2026-08-14 00:00:00")); // Python 3.10 reads a date as midnight
/// assert_eq!(t("2026-08-14T10:05:06+05:30").as_deref(), Some("2026-08-14 04:35:06"));
/// assert_eq!(t("2026-08-14T10:05Z").as_deref(), Some("2026-08-14 10:05:00"));
/// assert_eq!(t("2026-02-30T10:00"), None);
/// assert_eq!(t("soon"), None);
/// ```
pub fn parse_datetime(text: &str) -> Option<NaiveDateTime> {
    from_isoformat(text).and_then(to_utc).or_else(|| datetime_re(text).and_then(to_utc))
}

/// Django's `parse_date(text)`; `None` when Django returns `None` or raises.
/// `$` in `date_re` also matches before one final newline.
///
/// ```
/// use platform::dateparse::parse_date;
/// assert_eq!(parse_date("2026-8-4\n").map(|d| d.to_string()).as_deref(), Some("2026-08-04"));
/// assert_eq!(parse_date("2026-02-30"), None);
/// ```
pub fn parse_date(text: &str) -> Option<NaiveDate> {
    crate::time::parse_date(text.strip_suffix('\n').unwrap_or(text))
}

/// The first instant of `day`, or with `end` its last (to the microsecond):
/// a date filter's bound.
///
/// ```
/// use chrono::NaiveDate;
/// use platform::dateparse::day_bound;
/// let d = NaiveDate::from_ymd_opt(2026, 8, 14).unwrap();
/// assert_eq!(day_bound(d, false).to_string(), "2026-08-14 00:00:00");
/// assert_eq!(day_bound(d, true).to_string(), "2026-08-14 23:59:59.999999");
/// ```
pub fn day_bound(day: NaiveDate, end: bool) -> NaiveDateTime {
    if end { day.and_time(LAST_INSTANT) } else { day.and_time(NaiveTime::MIN) }
}

/// 23:59:59.999999.
const LAST_INSTANT: NaiveTime = match NaiveTime::from_hms_micro_opt(23, 59, 59, 999_999) {
    Some(t) => t,
    None => NaiveTime::MIN,
};

/// True for the bare `YYYY-MM-DD` form, which Python 3.10's
/// `datetime.fromisoformat` reads as midnight: a filter that means "up to
/// that day" must widen it to the end of the day itself.
///
/// ```
/// use platform::dateparse::is_iso_date;
/// assert!(is_iso_date("2026-08-14"));
/// assert!(!is_iso_date("2026-8-14"));
/// assert!(!is_iso_date("2026-08-14T00:00"));
/// ```
pub fn is_iso_date(text: &str) -> bool {
    iso_date(text.as_bytes()).is_some() && text.len() == 10
}

/// Python 3.10 `datetime.fromisoformat(text)`: the wall time and its offset
/// east of UTC in microseconds (`None` for a naive value); `None` where
/// Python raises.
///
/// ```
/// use platform::dateparse::fromisoformat;
/// let (t, off) = fromisoformat("2026-12-21T10:00:00.250+05:30").unwrap();
/// assert_eq!((t.to_string().as_str(), off), ("2026-12-21 10:00:00.250", Some(19_800_000_000)));
/// assert_eq!(fromisoformat("2026-12-21").unwrap().1, None);
/// assert_eq!(fromisoformat("2026-12-21T10:00+24:00"), None);
/// assert_eq!(fromisoformat("2026-02-30T10:00"), None);
/// ```
pub fn fromisoformat(text: &str) -> Option<(NaiveDateTime, Option<i64>)> {
    let p = from_isoformat(text)?;
    let (year, month, day) = p.date;
    let (hour, minute, second, micro) = p.time;
    if year < 1 || p.offset_us.is_some_and(|o| o.abs() >= 86_400_000_000) {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    Some((date.and_time(NaiveTime::from_hms_micro_opt(hour, minute, second, micro)?), p.offset_us))
}

#[allow(clippy::needless_pass_by_value)] // consumed by `and_then`
fn to_utc(p: Parts) -> Option<NaiveDateTime> {
    let (year, month, day) = p.date;
    let (hour, minute, second, micro) = p.time;
    if year < 1 {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let local = date.and_time(NaiveTime::from_hms_micro_opt(hour, minute, second, micro)?);
    let offset = p.offset_us.unwrap_or(0);
    if offset.abs() >= 86_400_000_000 {
        return None;
    }
    let utc = local.checked_sub_signed(Duration::microseconds(offset))?;
    (1..=9999).contains(&chrono::Datelike::year(&utc)).then_some(utc)
}

/// `n` ASCII digits at the start of `b`.
fn digits(b: &[u8], n: usize) -> Option<u32> {
    let run = b.get(..n)?;
    run.iter().all(u8::is_ascii_digit).then(|| run.iter().fold(0, |acc, d| acc * 10 + u32::from(d - b'0')))
}

/// CPython 3.10 `parse_isoformat_date`: `DDDD-DD-DD` at the start.
fn iso_date(b: &[u8]) -> Option<(i32, u32, u32)> {
    let y = digits(b, 4)?;
    let m = (b.get(4) == Some(&b'-')).then(|| digits(&b[5..], 2)).flatten()?;
    let d = (b.get(7) == Some(&b'-')).then(|| digits(&b[8..], 2)).flatten()?;
    Some((i32::try_from(y).ok()?, m, d))
}

/// CPython 3.10 `datetime.fromisoformat`.
fn from_isoformat(text: &str) -> Option<Parts> {
    let b = text.as_bytes();
    let date = iso_date(b)?;
    if b.len() == 10 {
        return Some(Parts { date, time: (0, 0, 0, 0), offset_us: None });
    }
    // Any one character separates the date from the time.
    let sep = text.get(10..)?.chars().next()?.len_utf8();
    let rest = b.get(10 + sep..)?;
    let tz_at = rest.iter().position(|c| matches!(c, b'+' | b'-')).unwrap_or(rest.len());
    let (time, more) = hh_mm_ss_ff(&rest[..tz_at], rest.get(tz_at).copied())?;
    if tz_at == rest.len() {
        return (!more).then_some(Parts { date, time, offset_us: None });
    }
    // `+HH:MM`, `+HH:MM:SS` or `+HH:MM:SS.ffffff`, nothing shorter.
    if ![6, 9, 16].contains(&(rest.len() - tz_at)) {
        return None;
    }
    let sign = if rest[tz_at] == b'-' { -1 } else { 1 };
    let ((h, m, s, us), tz_more) = hh_mm_ss_ff(&rest[tz_at + 1..], None)?;
    if tz_more {
        return None;
    }
    let secs = i64::from(h) * 3600 + i64::from(m) * 60 + i64::from(s);
    Some(Parts { date, time, offset_us: Some(sign * (secs * 1_000_000 + i64::from(us))) })
}

/// CPython 3.10 `parse_hh_mm_ss_ff` over `t`, where `after` is the byte that
/// follows `t` in the string (`None` at its end). The flag is true when
/// something other than the end of the string follows, which is an error
/// unless it is the time zone.
fn hh_mm_ss_ff(t: &[u8], after: Option<u8>) -> Option<((u32, u32, u32, u32), bool)> {
    let at = |i: usize| t.get(i).copied().or(if i == t.len() { after } else { None });
    let mut vals = [0u32; 3];
    let (mut n, mut p) = (0, 0);
    while n < 3 {
        vals[n] = digits(t.get(p..)?, 2)?;
        let c = at(p + 2);
        p += 3;
        n += 1;
        if p >= t.len() {
            return Some(((vals[0], vals[1], vals[2], 0), c.is_some()));
        }
        match c {
            Some(b':') => {}
            Some(b'.') => break,
            _ => return None,
        }
    }
    let frac = &t[p..];
    if frac.len() != 6 && frac.len() != 3 {
        return None;
    }
    let us = digits(frac, frac.len())? * if frac.len() == 3 { 1000 } else { 1 };
    Some(((vals[0], vals[1], vals[2], us), after.is_some()))
}

/// A run of 1..=`max` ASCII digits at `s[i..]` that is not followed by
/// another digit: what a greedy `\d{1,max}` followed by a non-digit matches.
fn run(s: &[u8], i: usize, max: usize) -> Option<(u32, usize)> {
    let len = s.get(i..)?.iter().take_while(|c| c.is_ascii_digit()).count();
    ((1..=max).contains(&len)).then(|| (digits(&s[i..], len).unwrap_or(0), i + len))
}

/// Django's `datetime_re`:
/// `\d{4}-\d{1,2}-\d{1,2}[T ]\d{1,2}:\d{1,2}(?::\d{1,2}(?:[.,]\d{1,6}\d{0,6})?)?\s*(Z|[+-]\d{2}(?::?\d{2})?)?$`.
#[allow(clippy::many_single_char_names)] // the regex's own group names
fn datetime_re(text: &str) -> Option<Parts> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let s = text.as_bytes();
    let y = digits(s, 4).filter(|_| s.get(4) == Some(&b'-'))?;
    let (m, i) = run(s, 5, 2).filter(|&(_, i)| s.get(i) == Some(&b'-'))?;
    let (d, i) = run(s, i + 1, 2).filter(|&(_, i)| matches!(s.get(i), Some(b'T' | b' ')))?;
    let (h, i) = run(s, i + 1, 2).filter(|&(_, i)| s.get(i) == Some(&b':'))?;
    let (mi, mut i) = run(s, i + 1, 2)?;
    let (mut sec, mut us) = (0, 0);
    if s.get(i) == Some(&b':') {
        (sec, i) = run(s, i + 1, 2)?;
        if matches!(s.get(i), Some(b'.' | b',')) {
            let len = s[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            if !(1..=12).contains(&len) {
                return None;
            }
            let kept = len.min(6);
            us = digits(&s[i + 1..], kept)? * 10u32.pow(u32::try_from(6 - kept).ok()?);
            i += 1 + len;
        }
    }
    let rest = text.get(i..)?.trim_start_matches(py::is_space).as_bytes();
    let offset_min: Option<i64> = match rest {
        [] => None,
        [b'Z'] => Some(0),
        [sign @ (b'+' | b'-'), tz @ ..] => {
            let hours = i64::from(digits(tz, 2)?);
            let mins = match &tz[2..] {
                [] => 0,
                [b':', mm @ ..] | mm if mm.len() == 2 => i64::from(digits(mm, 2)?),
                _ => return None,
            };
            Some(if *sign == b'-' { -(hours * 60 + mins) } else { hours * 60 + mins })
        }
        _ => return None,
    };
    Some(Parts {
        date: (i32::try_from(y).ok()?, m, d),
        time: (h, mi, sec, us),
        offset_us: offset_min.map(|m| m * 60_000_000),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Outputs of Django 4.2 on Python 3.10 (`parse_datetime`, then
    /// `parse_date`), converted to UTC; `None` where Django returned `None`
    /// or raised.
    const DJANGO: &[(&str, Option<&str>)] = &[
        ("2026-08-14", Some("2026-08-14 00:00:00")),
        ("2026-08-14T10", Some("2026-08-14 10:00:00")),
        ("2026-08-14T10:05", Some("2026-08-14 10:05:00")),
        ("2026-08-14 10:05:06", Some("2026-08-14 10:05:06")),
        ("2026-08-14T10:05:06.123", Some("2026-08-14 10:05:06.123")),
        ("2026-08-14T10:05:06.1234", Some("2026-08-14 10:05:06.123400")),
        ("2026-08-14T10:05:06.123456", Some("2026-08-14 10:05:06.123456")),
        ("2026-08-14T10:05:06+05:30", Some("2026-08-14 04:35:06")),
        ("2026-08-14T10:05:06-01:00", Some("2026-08-14 11:05:06")),
        ("2026-08-14T10:05:06Z", Some("2026-08-14 10:05:06")),
        ("2026-08-14T10:05Z", Some("2026-08-14 10:05:00")),
        ("2026-08-14T1:5", Some("2026-08-14 01:05:00")),
        ("2026-08-14 10:05:06 +0530", Some("2026-08-14 04:35:06")),
        ("2026-08-14T10:05:06,5", Some("2026-08-14 10:05:06.500")),
        ("2026-08-14T10:05:06.1234567", Some("2026-08-14 10:05:06.123456")),
        ("2026-8-14T10:05", Some("2026-08-14 10:05:00")),
        ("2026-13-01T10:00", None),
        ("2026-02-30", None),
        ("2026-08-14x10:05", Some("2026-08-14 10:05:00")),
        ("2026-08-14T25:00", None),
        ("2026-08-14T10:05+24:00", None),
        ("2026-08-14T10:05:06+05", Some("2026-08-14 05:05:06")),
        ("2026-08-14T10:05:06+0530", Some("2026-08-14 04:35:06")),
        ("2026-08-14é10:05", Some("2026-08-14 10:05:00")),
        ("x", None),
        ("", None),
        ("2026-08-14T", None),
        ("2026-08-14T10:05:06.123+05:30", Some("2026-08-14 04:35:06.123")),
        ("0001-01-01T00:00+01:00", None),
        ("2026-08-14T10:05\n", Some("2026-08-14 10:05:00")),
        ("2026-08-14T10:05:60", None),
        ("2026-08-14T10:05:06+05:30:15", Some("2026-08-14 04:34:51")),
        ("2026-08-14T10:05:06+05:75", Some("2026-08-14 03:50:06")),
        ("2026-08-14T10:05:+05:00", Some("2026-08-14 05:05:00")),
        ("2026-08-14T10:05:06:123456", Some("2026-08-14 10:05:06.123456")),
        ("2026-08-14T10:05.123", Some("2026-08-14 10:05:00.123")),
        ("2026-08-14T10:05:06.123+05:30:00.000001", Some("2026-08-14 04:35:06.122999")),
        ("2026-08-14T10:05:06.12", Some("2026-08-14 10:05:06.120")),
        ("2026-08-14T10+05:00", Some("2026-08-14 05:00:00")),
        ("2026-08-14T10:05:06+05:30:1", None),
    ];

    #[test]
    fn matches_django_on_python_3_10() {
        for (text, want) in DJANGO {
            let got = parse_datetime(text).map(|t| t.to_string());
            assert_eq!(got.as_deref(), *want, "parse_datetime({text:?})");
        }
    }

    #[test]
    fn dates_fall_back_to_date_re() {
        let d = |s: &str| parse_date(s).map(|d| d.to_string());
        assert_eq!(parse_datetime("2026-8-14"), None);
        assert_eq!(d("2026-8-14").as_deref(), Some("2026-08-14"));
        assert_eq!(parse_datetime("2026-08-14\n"), None);
        assert_eq!(d("2026-08-14\n").as_deref(), Some("2026-08-14"));
        assert_eq!(d("2026-08-14\n\n"), None);
    }
}
