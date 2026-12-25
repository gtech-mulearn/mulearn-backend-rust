//! The monthly review window (Django `monthly_review/window.py`): the last
//! two days of a month and the first two of the next, in India, all for the
//! month that ends.

use chrono::{Datelike, Duration, NaiveDate};
use serde_json::{Value, json};

/// Days before the month's end the window opens (inclusive of the last day).
pub const DAYS_BEFORE_END: i64 = 2;
/// Days after the month's end it stays open.
pub const DAYS_AFTER_END: i64 = 2;

/// One month's window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// Whether it is open today.
    pub is_open: bool,
    /// The reviewed month's year.
    pub year: i32,
    /// The reviewed month (1–12).
    pub month: u32,
    /// The month's first day.
    pub period_start: NaiveDate,
    /// The month's last day.
    pub period_end: NaiveDate,
    /// First open day.
    pub opens_on: NaiveDate,
    /// Last open day.
    pub closes_on: NaiveDate,
}

/// The month before `(year, month)`.
///
/// ```
/// assert_eq!(interns::reviews::window::previous(2026, 1), (2025, 12));
/// assert_eq!(interns::reviews::window::previous(2026, 7), (2026, 6));
/// ```
pub fn previous(year: i32, month: u32) -> (i32, u32) {
    if month > 1 { (year, month - 1) } else { (year - 1, 12) }
}

/// `window_for_month`: the window for reviewing `(year, month)`, closed.
///
/// ```
/// let w = interns::reviews::window::for_month(2024, 2);
/// assert_eq!((w.period_end.to_string(), w.opens_on.to_string(), w.closes_on.to_string()),
///     ("2024-02-29".into(), "2024-02-28".into(), "2024-03-02".into()));
/// ```
pub fn for_month(year: i32, month: u32) -> Window {
    let period_start = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(NaiveDate::MIN);
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let period_end = NaiveDate::from_ymd_opt(ny, nm, 1).and_then(|d| d.pred_opt()).unwrap_or(NaiveDate::MAX);
    Window {
        is_open: false,
        year,
        month,
        period_start,
        period_end,
        opens_on: period_end - Duration::days(DAYS_BEFORE_END - 1),
        closes_on: period_end + Duration::days(DAYS_AFTER_END),
    }
}

/// `get_monthly_review_window`: the window open on `today`, else the next
/// to open (the current month's).
///
/// ```
/// use interns::reviews::window::current;
/// let d = |m, n| chrono::NaiveDate::from_ymd_opt(2026, m, n).unwrap();
/// assert!(current(d(10, 30)).is_open && current(d(10, 30)).month == 10);
/// assert!(current(d(11, 2)).is_open && current(d(11, 2)).month == 10);
/// assert!(!current(d(11, 3)).is_open && current(d(11, 3)).month == 11);
/// assert!(!current(d(10, 29)).is_open);
/// ```
pub fn current(today: NaiveDate) -> Window {
    let (py, pm) = previous(today.year(), today.month());
    for (y, m) in [(py, pm), (today.year(), today.month())] {
        let w = for_month(y, m);
        if w.opens_on <= today && today <= w.closes_on {
            return Window { is_open: true, ..w };
        }
    }
    for_month(today.year(), today.month())
}

impl Window {
    /// `"October 2026"`.
    ///
    /// ```
    /// assert_eq!(interns::reviews::window::for_month(2026, 10).label(), "October 2026");
    /// ```
    pub fn label(&self) -> String {
        format!("{} {}", self.period_start.format("%B"), self.year)
    }

    /// `to_dict()`.
    pub fn json(&self) -> Value {
        json!({
            "window_open": self.is_open,
            "year": self.year,
            "month": self.month,
            "month_name": self.period_start.format("%B").to_string(),
            "period_start": self.period_start.to_string(),
            "period_end": self.period_end.to_string(),
            "opens_on": self.opens_on.to_string(),
            "closes_on": self.closes_on.to_string(),
        })
    }
}

/// Days of `[start, end]` inside `[from, to]`, the calendar days a leave
/// counts in a period.
///
/// ```
/// use interns::reviews::window::overlap_days;
/// let d = |m, n| chrono::NaiveDate::from_ymd_opt(2026, m, n).unwrap();
/// assert_eq!(overlap_days((d(10, 30), d(11, 2)), (d(10, 1), d(10, 31))), 2);
/// assert_eq!(overlap_days((d(9, 1), d(9, 2)), (d(10, 1), d(10, 31))), 0);
/// ```
pub fn overlap_days((start, end): (NaiveDate, NaiveDate), (from, to): (NaiveDate, NaiveDate)) -> i64 {
    ((end.min(to) - start.max(from)).num_days() + 1).max(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn the_window_spans_four_days() {
        let w = for_month(2026, 12);
        assert_eq!(w.json()["month_name"], "December");
        assert_eq!((w.opens_on.to_string(), w.closes_on.to_string()), ("2026-12-30".into(), "2027-01-02".into()));
        let jan = current(NaiveDate::from_ymd_opt(2027, 1, 2).unwrap());
        assert!(jan.is_open && jan.year == 2026 && jan.month == 12);
    }

    proptest! {
        #[test]
        fn open_windows_cover_today(days in 0i64..3000) {
            let today = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap() + Duration::days(days);
            let w = current(today);
            prop_assert_eq!(w.is_open, w.opens_on <= today && today <= w.closes_on);
            prop_assert_eq!((w.closes_on - w.opens_on).num_days(), 3);
            prop_assert!(w.period_start.day() == 1 && w.period_end.month() == w.month);
        }
    }
}
