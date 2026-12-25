//! The occurrences of a recurring session (Django
//! api/dashboard/mentor/session_recurrence_helper.py
//! `generate_recurring_sessions`).
//!
//! Each start is the previous one plus the interval; a monthly step clamps
//! to the month's last day and the next step starts from the clamped day
//! (`relativedelta`). The series stops at the end date (compared by day) or
//! after [`MAX`] occurrences; it is truncated when one more would still fall
//! on or before the end date.

use chrono::{Days, Months, NaiveDate, NaiveDateTime};

/// `MAX_RECURRENCE_COUNT`: the most occurrences after the first.
pub const MAX: usize = 50;

/// `RecurrenceType`'s values.
pub const TYPES: [&str; 3] = ["DAILY", "WEEKLY", "MONTHLY"];

/// How a series repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    /// `DAILY`, `WEEKLY` or `MONTHLY`.
    pub kind: &'static str,
    /// Every how many units (at least 1).
    pub interval: u32,
    /// The last day an occurrence may start on.
    pub end: NaiveDate,
}

impl Rule {
    /// The start after `start`; none past the calendar's range.
    fn next(&self, start: NaiveDateTime) -> Option<NaiveDateTime> {
        match self.kind {
            "DAILY" => start.checked_add_days(Days::new(u64::from(self.interval))),
            "WEEKLY" => start.checked_add_days(Days::new(u64::from(self.interval) * 7)),
            "MONTHLY" => start.checked_add_months(Months::new(self.interval)),
            _ => None,
        }
    }

    /// The starts after `first`, and whether the cap cut the series short.
    ///
    /// ```
    /// use chrono::NaiveDate;
    /// use mentors::sessions::recur::Rule;
    /// let at = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(9, 0, 0).unwrap();
    /// let rule = Rule { kind: "MONTHLY", interval: 1, end: NaiveDate::from_ymd_opt(2026, 4, 30).unwrap() };
    /// let (starts, cut) = rule.starts(at(2026, 1, 31));
    /// assert_eq!(starts, [at(2026, 2, 28), at(2026, 3, 28), at(2026, 4, 28)]);
    /// assert!(!cut);
    /// ```
    pub fn starts(&self, first: NaiveDateTime) -> (Vec<NaiveDateTime>, bool) {
        let mut out = Vec::new();
        let mut current = first;
        while out.len() < MAX {
            match self.next(current) {
                Some(next) if next.date() <= self.end => {
                    out.push(next);
                    current = next;
                }
                _ => return (out, false),
            }
        }
        let cut = self.next(current).is_some_and(|n| n.date() <= self.end);
        (out, cut)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, m: u32, d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(9, 30, 0).unwrap()
    }

    fn rule(kind: &'static str, interval: u32, end: NaiveDateTime) -> Rule {
        Rule { kind, interval, end: end.date() }
    }

    #[test]
    fn days_and_weeks_step_to_the_end_day_inclusive() {
        let (s, cut) = rule("DAILY", 2, at(2026, 1, 5)).starts(at(2026, 1, 1));
        assert_eq!(s, [at(2026, 1, 3), at(2026, 1, 5)]);
        assert!(!cut);
        let (s, _) = rule("WEEKLY", 1, at(2026, 1, 15)).starts(at(2026, 1, 1));
        assert_eq!(s, [at(2026, 1, 8), at(2026, 1, 15)]);
        let (s, _) = rule("WEEKLY", 1, at(2026, 1, 7)).starts(at(2026, 1, 1));
        assert_eq!(s, Vec::<NaiveDateTime>::new());
        let (s, _) = rule("YEARLY", 1, at(2027, 1, 7)).starts(at(2026, 1, 1));
        assert_eq!(s, Vec::<NaiveDateTime>::new());
    }

    #[test]
    fn the_cap_reports_a_cut_only_when_more_would_fit() {
        let (s, cut) = rule("DAILY", 1, at(2026, 12, 31)).starts(at(2026, 1, 1));
        assert_eq!(s.len(), MAX);
        assert_eq!(s[MAX - 1], at(2026, 2, 20));
        assert!(cut);
        let (s, cut) = rule("DAILY", 1, at(2026, 2, 20)).starts(at(2026, 1, 1));
        assert_eq!(s.len(), MAX);
        assert!(!cut);
        let (s, cut) = rule("DAILY", 1, at(2026, 2, 21)).starts(at(2026, 1, 1));
        assert_eq!(s.len(), MAX);
        assert!(cut);
    }

    #[test]
    fn a_step_past_the_calendar_ends_the_series() {
        let (s, cut) = rule("DAILY", u32::MAX, at(2026, 12, 31)).starts(at(2026, 1, 1));
        assert!(s.is_empty() && !cut);
    }
}
