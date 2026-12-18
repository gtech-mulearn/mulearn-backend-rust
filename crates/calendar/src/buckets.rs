//! Which bucket (`upcoming`, `ongoing`, `completed`) a session or event goes in.
//!
//! Sessions follow the dashboard calendar's rule on every calendar
//! ([ADR 0029](../../../docs/adr/0029-public-session-calendars-follow-the-dashboard.md),
//! W1-B8):
//!
//! | Status | Bucket |
//! |---|---|
//! | `SCHEDULED`, starting later | upcoming |
//! | `SCHEDULED`, already started | ongoing |
//! | `COMPLETED`, `CANCELLED`, `REJECTED` | completed |
//! | `REQUESTED`, `PENDING_APPROVAL` | not shown |
//!
//! Events go by status: `published` is upcoming, `ongoing` ongoing,
//! `completed` completed; no other status is listed.

use chrono::NaiveDateTime;
use serde::Serialize;

/// One of the three lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bucket {
    /// Not started.
    Upcoming,
    /// Running.
    Ongoing,
    /// Over.
    Completed,
}

impl Bucket {
    /// Every bucket, in answer order.
    pub const ALL: [Self; 3] = [Self::Upcoming, Self::Ongoing, Self::Completed];

    /// The bucket a `status` filter names (`upcoming`, `ongoing`,
    /// `completed`, any case); `None` for anything else.
    ///
    /// ```
    /// use calendar::buckets::Bucket;
    /// assert_eq!(Bucket::named("Ongoing"), Some(Bucket::Ongoing));
    /// assert_eq!(Bucket::named("live"), None);
    /// ```
    pub fn named(text: &str) -> Option<Self> {
        match text.to_lowercase().as_str() {
            "upcoming" => Some(Self::Upcoming),
            "ongoing" => Some(Self::Ongoing),
            "completed" => Some(Self::Completed),
            _ => None,
        }
    }

    /// The event status listed in this bucket.
    pub fn event_status(self) -> &'static str {
        match self {
            Self::Upcoming => "published",
            Self::Ongoing => "ongoing",
            Self::Completed => "completed",
        }
    }

    /// The session statuses that can land in this bucket.
    pub fn session_statuses(self) -> &'static [&'static str] {
        match self {
            Self::Upcoming | Self::Ongoing => &["SCHEDULED"],
            Self::Completed => &["COMPLETED", "CANCELLED", "REJECTED"],
        }
    }
}

/// Session statuses some calendar shows.
pub const SHOWN_SESSION_STATUSES: [&str; 4] = ["SCHEDULED", "COMPLETED", "CANCELLED", "REJECTED"];

/// The bucket of a session with `status` that starts at `starts_at`, at
/// `now`; `None` when no calendar shows it.
///
/// ```
/// use calendar::buckets::{Bucket, session};
/// let t = |h| chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(h, 0, 0).unwrap();
/// assert_eq!(session("SCHEDULED", t(10), t(9)), Some(Bucket::Upcoming));
/// assert_eq!(session("SCHEDULED", t(10), t(10)), Some(Bucket::Ongoing));
/// assert_eq!(session("CANCELLED", t(10), t(9)), Some(Bucket::Completed));
/// assert_eq!(session("REQUESTED", t(10), t(9)), None);
/// ```
pub fn session(status: &str, starts_at: NaiveDateTime, now: NaiveDateTime) -> Option<Bucket> {
    match status {
        "SCHEDULED" if starts_at > now => Some(Bucket::Upcoming),
        "SCHEDULED" => Some(Bucket::Ongoing),
        "COMPLETED" | "CANCELLED" | "REJECTED" => Some(Bucket::Completed),
        _ => None,
    }
}

/// The bucket of an event with `status`; `None` when it is not listed.
///
/// ```
/// use calendar::buckets::{Bucket, event};
/// assert_eq!(event("published"), Some(Bucket::Upcoming));
/// assert_eq!(event("draft"), None);
/// ```
pub fn event(status: &str) -> Option<Bucket> {
    Bucket::ALL.into_iter().find(|b| b.event_status() == status)
}

/// The three lists, serialised as `{upcoming, ongoing, completed}`.
#[derive(Debug, Serialize)]
pub struct Buckets<T> {
    /// Not started.
    pub upcoming: Vec<T>,
    /// Running.
    pub ongoing: Vec<T>,
    /// Over.
    pub completed: Vec<T>,
}

impl<T> Default for Buckets<T> {
    fn default() -> Self {
        Self { upcoming: Vec::new(), ongoing: Vec::new(), completed: Vec::new() }
    }
}

impl<T> Buckets<T> {
    /// The list for `bucket`.
    pub fn list(&mut self, bucket: Bucket) -> &mut Vec<T> {
        match bucket {
            Bucket::Upcoming => &mut self.upcoming,
            Bucket::Ongoing => &mut self.ongoing,
            Bucket::Completed => &mut self.completed,
        }
    }

    /// Adds `item` to `bucket` unless that list already holds `cap` items.
    pub fn push(&mut self, bucket: Bucket, item: T, cap: usize) {
        let list = self.list(bucket);
        if list.len() < cap {
            list.push(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, NaiveDate};
    use proptest::prelude::*;

    const STATUSES: [&str; 6] = ["REQUESTED", "PENDING_APPROVAL", "SCHEDULED", "COMPLETED", "CANCELLED", "REJECTED"];

    fn at(minutes: i64) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap() + Duration::minutes(minutes)
    }

    proptest! {
        /// A shown session lands in exactly one bucket whatever the clock,
        /// that bucket allows its status, and a hidden one never shows.
        #[test]
        fn one_bucket_for_any_clock(s in 0..STATUSES.len(), start in -10_000i64..10_000, now in -10_000i64..10_000) {
            let status = STATUSES[s];
            let got = session(status, at(start), at(now));
            prop_assert_eq!(got.is_some(), SHOWN_SESSION_STATUSES.contains(&status));
            if let Some(b) = got {
                prop_assert!(b.session_statuses().contains(&status));
                let others = Bucket::ALL.iter().filter(|o| **o != b && o.session_statuses().contains(&status)).count();
                prop_assert!(others <= 1, "SCHEDULED is split by the clock, nothing else is shared");
            }
        }

        /// A scheduled session moves from upcoming to ongoing once, when it
        /// starts, and never back.
        #[test]
        fn scheduled_sessions_only_move_forward(start in -1000i64..1000, a in -2000i64..2000, b in -2000i64..2000) {
            let (early, late) = (a.min(b), a.max(b));
            let first = session("SCHEDULED", at(start), at(early)).unwrap();
            let then = session("SCHEDULED", at(start), at(late)).unwrap();
            prop_assert!(!(first == Bucket::Ongoing && then == Bucket::Upcoming));
            prop_assert_eq!(first == Bucket::Upcoming, start > early);
        }
    }

    #[test]
    fn event_buckets_match_their_filter_names() {
        for b in Bucket::ALL {
            assert_eq!(event(b.event_status()), Some(b));
        }
        for hidden in ["draft", "cancelled", "rejected", "PUBLISHED"] {
            assert_eq!(event(hidden), None, "{hidden}");
        }
    }

    #[test]
    fn caps_apply_per_bucket() {
        let mut b = Buckets::default();
        for i in 0..5 {
            b.push(Bucket::Upcoming, i, 3);
            b.push(Bucket::Completed, i, 10);
        }
        assert_eq!((b.upcoming.len(), b.ongoing.len(), b.completed.len()), (3, 0, 5));
    }
}
