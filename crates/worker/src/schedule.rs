//! When scheduled jobs run: Django's `CELERY_BEAT_SCHEDULE` crontabs, in
//! UTC as Celery reads them (discovery D §2.1, §6.3).
//!
//! An entry runs a registered job with no arguments at every *slot* of its
//! timing: every N minutes, hourly at a minute, or daily at a time. The
//! [`decide`] rule says what the scheduler does with the latest slot, given
//! the last slot it recorded for the job:
//! - a slot already recorded is skipped;
//! - a daily slot that has not run yet runs, however late, so a slot missed
//!   while no scheduler ran (a deploy, W5-CEL-20) runs once at the next
//!   start; one catch-up, never one per missed day. With no record at all
//!   (the job's first start) the slot is only recorded;
//! - a minute or hourly slot runs while it is fresh (within half its period)
//!   and is otherwise recorded unrun: the next slot is near.

use chrono::{DateTime, TimeDelta, Utc};

/// The timing of an entry, in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Every {
    /// Every `n` minutes, on the minutes of the hour divisible by `n`
    /// (Celery's `crontab(minute="*/n")`); `n` divides 60.
    Minutes(u32),
    /// Hourly at `minute` (`crontab(minute=m)`).
    Hourly {
        /// Minute of the hour, 0 to 59.
        minute: u32,
    },
    /// Daily at `hour:minute` (`crontab(hour=h, minute=m)`).
    Daily {
        /// Hour of the day, 0 to 23.
        hour: u32,
        /// Minute of the hour, 0 to 59.
        minute: u32,
    },
}

/// One scheduled job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// A registered task name ([`crate::registry::Job::NAME`]), started with
    /// no arguments.
    pub job: &'static str,
    /// When.
    pub every: Every,
}

/// What the scheduler does with an entry at a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Claim this slot and queue the job.
    Run(DateTime<Utc>),
    /// Record this slot as seen without running it.
    Seed(DateTime<Utc>),
    /// Nothing to do.
    Skip,
}

impl Every {
    /// Whether the timing is one the scheduler can keep.
    ///
    /// ```
    /// use worker::schedule::Every;
    /// assert!(Every::Minutes(15).is_valid() && Every::Daily { hour: 18, minute: 30 }.is_valid());
    /// assert!(!Every::Minutes(7).is_valid() && !Every::Minutes(0).is_valid());
    /// assert!(!Every::Hourly { minute: 60 }.is_valid() && !Every::Daily { hour: 24, minute: 0 }.is_valid());
    /// ```
    pub fn is_valid(self) -> bool {
        match self {
            Self::Minutes(n) => (1..=60).contains(&n) && 60 % n == 0,
            Self::Hourly { minute } => minute < 60,
            Self::Daily { hour, minute } => hour < 24 && minute < 60,
        }
    }

    /// Seconds between two slots, and the first slot's offset from midnight
    /// UTC (Unix days are 86,400 s, hours 3,600 s).
    fn period_and_offset(self) -> (i64, i64) {
        match self {
            Self::Minutes(n) => (i64::from(n) * 60, 0),
            Self::Hourly { minute } => (3600, i64::from(minute) * 60),
            Self::Daily { hour, minute } => (86_400, i64::from(hour) * 3600 + i64::from(minute) * 60),
        }
    }

    /// The time between two slots.
    pub fn period(self) -> TimeDelta {
        TimeDelta::seconds(self.period_and_offset().0)
    }

    /// The latest slot at or before `now`, a whole minute.
    ///
    /// ```
    /// use worker::schedule::Every;
    /// let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().to_utc();
    /// let now = at("2026-12-26T00:04:59.9Z");
    /// assert_eq!(Every::Daily { hour: 0, minute: 5 }.slot(now), at("2026-12-25T00:05:00Z"));
    /// assert_eq!(Every::Hourly { minute: 5 }.slot(now), at("2026-12-25T23:05:00Z"));
    /// assert_eq!(Every::Minutes(15).slot(now), at("2026-12-26T00:00:00Z"));
    /// ```
    pub fn slot(self, now: DateTime<Utc>) -> DateTime<Utc> {
        let (period, offset) = self.period_and_offset();
        let t = now.timestamp();
        DateTime::from_timestamp(t - (t - offset).rem_euclid(period), 0).unwrap_or(now)
    }
}

/// What to do with `every`'s latest slot at `now`, `last` being the latest
/// slot recorded for the job (see the module rule).
///
/// ```
/// use worker::schedule::{Decision, Every, decide};
/// let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().to_utc();
/// let daily = Every::Daily { hour: 0, minute: 5 };
/// let (now, today, yesterday) = (at("2026-12-26T10:00:00Z"), at("2026-12-26T00:05:00Z"), at("2026-12-25T00:05:00Z"));
/// assert_eq!(decide(daily, now, Some(yesterday)), Decision::Run(today), "missed: catch up once");
/// assert_eq!(decide(daily, now, Some(today)), Decision::Skip);
/// assert_eq!(decide(daily, now, None), Decision::Seed(today), "first start");
/// ```
pub fn decide(every: Every, now: DateTime<Utc>, last: Option<DateTime<Utc>>) -> Decision {
    let slot = every.slot(now);
    if last.is_some_and(|last| last >= slot) {
        return Decision::Skip;
    }
    let runs = match every {
        Every::Daily { .. } => last.is_some(),
        Every::Minutes(_) | Every::Hourly { .. } => now - slot <= every.period() / 2,
    };
    if runs { Decision::Run(slot) } else { Decision::Seed(slot) }
}

/// The claim key's lifetime for one slot: two periods, at least ten
/// minutes, so a slot cannot be claimed again while it is still the latest.
///
/// ```
/// use worker::schedule::{Every, claim_ttl};
/// assert_eq!(claim_ttl(Every::Daily { hour: 0, minute: 5 }), 172_800);
/// assert_eq!(claim_ttl(Every::Minutes(1)), 600);
/// ```
pub fn claim_ttl(every: Every) -> u64 {
    (every.period_and_offset().0 * 2).max(600).unsigned_abs()
}

/// A slot as it appears in its claim key: `2026-12-26T00:05Z`.
///
/// ```
/// let at = chrono::DateTime::parse_from_rfc3339("2026-12-26T00:05:00Z").unwrap().to_utc();
/// assert_eq!(worker::schedule::slot_id(at), "2026-12-26T00:05Z");
/// ```
pub fn slot_id(slot: DateTime<Utc>) -> String {
    slot.format("%Y-%m-%dT%H:%MZ").to_string()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().to_utc()
    }

    #[test]
    fn slots_fall_on_their_minutes() {
        let now = at("2026-12-26T18:34:10Z");
        assert_eq!(Every::Daily { hour: 18, minute: 30 }.slot(now), at("2026-12-26T18:30:00Z"));
        assert_eq!(Every::Daily { hour: 18, minute: 35 }.slot(now), at("2026-12-25T18:35:00Z"));
        assert_eq!(Every::Hourly { minute: 5 }.slot(now), at("2026-12-26T18:05:00Z"));
        assert_eq!(Every::Minutes(15).slot(now), at("2026-12-26T18:30:00Z"));
        assert_eq!(Every::Minutes(30).slot(now), at("2026-12-26T18:30:00Z"));
        assert_eq!(Every::Minutes(1).slot(now), at("2026-12-26T18:34:00Z"));
        assert_eq!(Every::Minutes(60).slot(now), at("2026-12-26T18:00:00Z"));
        let exact = at("2026-12-26T00:05:00Z");
        assert_eq!(Every::Daily { hour: 0, minute: 5 }.slot(exact), exact, "a slot starts on its minute");
    }

    #[test]
    fn periods() {
        assert_eq!(Every::Minutes(15).period(), TimeDelta::minutes(15));
        assert_eq!(Every::Hourly { minute: 5 }.period(), TimeDelta::hours(1));
        assert_eq!(Every::Daily { hour: 1, minute: 40 }.period(), TimeDelta::days(1));
    }

    #[test]
    fn fresh_minute_and_hourly_slots_run_stale_ones_are_seeded() {
        let every = Every::Minutes(15);
        let slot = at("2026-12-26T10:00:00Z");
        assert_eq!(decide(every, at("2026-12-26T10:07:30Z"), None), Decision::Run(slot), "half the period");
        assert_eq!(decide(every, at("2026-12-26T10:07:31Z"), None), Decision::Seed(slot));
        assert_eq!(decide(every, at("2026-12-26T10:00:05Z"), Some(slot)), Decision::Skip);
        let earlier = at("2026-12-26T09:45:00Z");
        assert_eq!(decide(every, at("2026-12-26T10:00:05Z"), Some(earlier)), Decision::Run(slot));
        let hourly = Every::Hourly { minute: 5 };
        assert_eq!(decide(hourly, at("2026-12-26T10:40:00Z"), None), Decision::Seed(at("2026-12-26T10:05:00Z")));
        assert_eq!(decide(hourly, at("2026-12-26T10:06:00Z"), None), Decision::Run(at("2026-12-26T10:05:00Z")));
    }

    #[test]
    fn a_daily_slot_runs_late_once() {
        let daily = Every::Daily { hour: 0, minute: 5 };
        let three_days_ago = at("2026-12-23T00:05:00Z");
        let now = at("2026-12-26T23:59:00Z");
        assert_eq!(decide(daily, now, Some(three_days_ago)), Decision::Run(at("2026-12-26T00:05:00Z")));
        assert_eq!(decide(daily, at("2026-12-26T00:04:00Z"), Some(at("2026-12-25T00:05:00Z"))), Decision::Skip);
    }

    #[test]
    fn claim_lifetimes_cover_two_periods() {
        assert_eq!(claim_ttl(Every::Minutes(15)), 1800);
        assert_eq!(claim_ttl(Every::Hourly { minute: 5 }), 7200);
    }

    proptest! {
        #[test]
        fn a_slot_is_the_latest_matching_minute(secs in 1_700_000_000_i64..1_900_000_000, pick in 0_usize..6) {
            let every = [Every::Minutes(1), Every::Minutes(15), Every::Minutes(30), Every::Hourly { minute: 5 },
                Every::Daily { hour: 0, minute: 5 }, Every::Daily { hour: 18, minute: 35 }][pick];
            let now = DateTime::from_timestamp(secs, 0).unwrap();
            let slot = every.slot(now);
            prop_assert!(slot <= now && now - slot < every.period());
            prop_assert_eq!(slot.timestamp() % 60, 0);
            prop_assert_eq!(every.slot(slot), slot);
            prop_assert_eq!(every.slot(slot - TimeDelta::seconds(1)), slot - every.period());
        }
    }
}
