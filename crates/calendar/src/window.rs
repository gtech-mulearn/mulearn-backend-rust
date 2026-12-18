//! The time window of a calendar request. Bounds are UTC, as in Django
//! ([ADR 0026](../../../docs/adr/0026-days-and-months-stay-utc.md)).
//!
//! - The seven public calendars take an optional `month=YYYY-MM`
//!   ([`public_month`]). Django ignored a value it could not read and sent
//!   the whole history; here it is a 400 (W1-B9,
//!   [ADR 0025](../../../docs/adr/0025-calendars-no-default-window-strict-month.md)).
//! - The dashboard calendar needs a month name and year, or a date range
//!   ([`dashboard`]), with Django's messages.

use chrono::{Datelike, Days, NaiveDate, NaiveDateTime};
use platform::envelope::ApiError;
use platform::pagination::query_last;
use platform::time::strptime_ymd;

/// The 400 text for a month that cannot be read.
pub const INVALID_MONTH: &str = "Invalid month provided.";
/// `MAX_DATE_RANGE_DAYS`.
pub const MAX_RANGE_DAYS: i64 = 93;

/// A calendar month.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Month {
    /// 1 to 9999.
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
}

impl Month {
    /// `month` 1–12 of `year` 1–9999.
    pub fn new(year: i32, month: u32) -> Option<Self> {
        ((1..=9999).contains(&year) && (1..=12).contains(&month)).then_some(Self { year, month })
    }

    /// `[first day 00:00, first day of the next month 00:00)`.
    ///
    /// ```
    /// let m = calendar::window::Month::new(2026, 12).unwrap();
    /// let (a, b) = m.bounds();
    /// assert_eq!((a.to_string(), b.to_string()), ("2026-12-01 00:00:00".into(), "2027-01-01 00:00:00".into()));
    /// ```
    pub fn bounds(self) -> (NaiveDateTime, NaiveDateTime) {
        let (y, m) = if self.month == 12 { (self.year + 1, 1) } else { (self.year, self.month + 1) };
        (midnight(self.year, self.month), midnight(y, m))
    }
}

fn midnight(year: i32, month: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(year, month, 1).expect("a valid month").and_hms_opt(0, 0, 0).expect("midnight")
}

/// A public calendar's `month`: `None` when absent or empty, as in Django;
/// a 400 unless it is `YYYY-MM` or `YYYY-M` with a month from 1 to 12.
///
/// ```
/// use calendar::window::{Month, public_month};
/// assert_eq!(public_month(Some("month=2026-3")).unwrap(), Month::new(2026, 3));
/// assert_eq!(public_month(Some("month=")).unwrap(), None);
/// assert_eq!(public_month(None).unwrap(), None);
/// for bad in ["2026-13", "2026-00", "December", "26-01", "2026-012", " 2026-01", "2026-01-01", "0000-01"] {
///     assert!(public_month(Some(&format!("month={bad}"))).is_err(), "{bad}");
/// }
/// ```
pub fn public_month(raw: Option<&str>) -> Result<Option<Month>, ApiError> {
    let Some(text) = query_last(raw, "month").filter(|t| !t.is_empty()) else { return Ok(None) };
    parse_month(&text).map(Some).ok_or_else(|| ApiError::bad(INVALID_MONTH))
}

fn parse_month(text: &str) -> Option<Month> {
    let (y, m) = text.split_once('-')?;
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if y.len() != 4 || !digits(y) || !(1..=2).contains(&m.len()) || !digits(m) {
        return None;
    }
    Month::new(y.parse().ok()?, m.parse().ok()?)
}

/// Month names and abbreviations the dashboard calendar takes.
const MONTHS: [(&str, u32); 23] = [
    ("january", 1),
    ("jan", 1),
    ("february", 2),
    ("feb", 2),
    ("march", 3),
    ("mar", 3),
    ("april", 4),
    ("apr", 4),
    ("may", 5),
    ("june", 6),
    ("jun", 6),
    ("july", 7),
    ("jul", 7),
    ("august", 8),
    ("aug", 8),
    ("september", 9),
    ("sep", 9),
    ("october", 10),
    ("oct", 10),
    ("november", 11),
    ("nov", 11),
    ("december", 12),
    ("dec", 12),
];

/// The dashboard calendar's window `[start, end)`:
/// - `month` (a name such as `march` or `mar`, any case) and `year` (the
///   current UTC year when missing or not all digits);
/// - else `start_date` and `end_date` (`YYYY-MM-DD`, both included, at most
///   93 days apart);
/// - else 400 asking for one of the two.
///
/// ```
/// use calendar::window::dashboard;
/// let (a, b) = dashboard(Some("month=Feb&year=2028"), 2026).unwrap();
/// assert_eq!((a.to_string(), b.to_string()), ("2028-02-01 00:00:00".into(), "2028-03-01 00:00:00".into()));
/// let (a, b) = dashboard(Some("start_date=2026-01-01&end_date=2026-01-01"), 2026).unwrap();
/// assert_eq!((a.to_string(), b.to_string()), ("2026-01-01 00:00:00".into(), "2026-01-02 00:00:00".into()));
/// assert!(dashboard(Some("start_date=2026-01-01&end_date=2026-04-04"), 2026).is_err());
/// assert!(dashboard(Some("start_date=2026-01-01"), 2026).is_err());
/// ```
pub fn dashboard(raw: Option<&str>, this_year: i32) -> Result<(NaiveDateTime, NaiveDateTime), ApiError> {
    let get = |key| query_last(raw, key).filter(|v| !v.is_empty());
    if let Some(name) = get("month") {
        let name = name.to_lowercase();
        let name = name.trim();
        let Some(&(_, month)) = MONTHS.iter().find(|(n, _)| *n == name) else {
            return Err(ApiError::bad(INVALID_MONTH));
        };
        let year = match get("year") {
            Some(y) if y.bytes().all(|b| b.is_ascii_digit()) => y.parse::<i32>().ok(),
            _ => Some(this_year),
        };
        // Django builds the next month's first day too, so December 9999 fails.
        let month = year.and_then(|y| Month::new(y, month)).filter(|m| m.month < 12 || m.year < 9999);
        return month.map(Month::bounds).ok_or_else(|| ApiError::bad("Invalid year provided."));
    }
    let (Some(start), Some(end)) = (get("start_date"), get("end_date")) else {
        return Err(ApiError::bad("Please provide either (month) OR (start_date and end_date)."));
    };
    let day = |d: NaiveDate| d.and_hms_opt(0, 0, 0).expect("midnight");
    // Python's datetime stops at year 9999, so the day after 9999-12-31 fails.
    let next = |e: NaiveDate| e.checked_add_days(Days::new(1)).filter(|n| n.year() <= 9999);
    let parsed = strptime_ymd(&start).zip(strptime_ymd(&end).and_then(next));
    let Some((start, end)) = parsed.map(|(s, e)| (day(s), day(e))) else {
        return Err(ApiError::bad("Invalid date format. Use YYYY-MM-DD."));
    };
    if start >= end {
        return Err(ApiError::bad("start_date must be before or equal to end_date."));
    }
    if (end - start).num_days() > MAX_RANGE_DAYS {
        return Err(ApiError::bad(format!("Date range must not exceed {MAX_RANGE_DAYS} days.")));
    }
    Ok((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn general(e: &ApiError) -> String {
        match e {
            ApiError::BadRequest { message, .. } => message.general[0].as_str().unwrap_or_default().to_owned(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn dashboard_messages_follow_django() {
        let msg = |q: &str| general(&dashboard(Some(q), 2026).unwrap_err());
        assert_eq!(msg("month=foo"), INVALID_MONTH);
        assert_eq!(msg("month=%20"), INVALID_MONTH);
        assert_eq!(msg("month=dec&year=9999"), "Invalid year provided.");
        assert_eq!(msg("month=jan&year=0"), "Invalid year provided.");
        assert_eq!(msg("start_date=2026-01-02&end_date=2026-01-01"), "start_date must be before or equal to end_date.");
        assert_eq!(msg("start_date=2026-1-x&end_date=2026-01-01"), "Invalid date format. Use YYYY-MM-DD.");
        assert_eq!(msg("start_date=2026-01-01&end_date=9999-12-31"), "Invalid date format. Use YYYY-MM-DD.");
        assert_eq!(msg("year=2026"), "Please provide either (month) OR (start_date and end_date).");
        assert_eq!(
            msg("start_date=&end_date=2026-01-01"),
            "Please provide either (month) OR (start_date and end_date)."
        );
        // A month wins over a range; a year that is not all digits means this year.
        let (a, _) = dashboard(Some("month=%20JUNE%20&year=x&start_date=bad"), 2031).unwrap();
        assert_eq!(a.to_string(), "2031-06-01 00:00:00");
        // 93 days is the most.
        assert!(dashboard(Some("start_date=2026-01-01&end_date=2026-04-03"), 2026).is_ok());
    }

    proptest! {
        /// Every valid month gives a range of 28 to 31 days, and its text
        /// form reads back as the same month.
        #[test]
        fn months_round_trip(year in 1..=9998i32, month in 1..=12u32, pad in any::<bool>()) {
            let m = Month::new(year, month).unwrap();
            let (a, b) = m.bounds();
            prop_assert!((28..=31).contains(&(b - a).num_days()));
            let text = if pad { format!("{year:04}-{month:02}") } else { format!("{year:04}-{month}") };
            prop_assert_eq!(parse_month(&text), Some(m));
        }

        /// Only `YYYY-M` and `YYYY-MM` read as a month: no sign, space,
        /// extra digit or trailing text.
        #[test]
        fn only_exact_months_are_read(text in "[0-9 +-]{0,9}|\\PC{0,12}") {
            if let Some(m) = parse_month(&text) {
                let short = format!("{:04}-{}", m.year, m.month);
                let padded = format!("{:04}-{:02}", m.year, m.month);
                prop_assert!(text == short || text == padded, "{text:?} read as {m:?}");
            }
        }
    }
}
