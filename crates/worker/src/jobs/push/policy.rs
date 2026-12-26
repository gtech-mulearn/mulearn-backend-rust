//! Django's `api/push/policy.py`: the pure sending rules. The sender and
//! the engine gather the facts; these functions decide.
//!
//! One change (W5-CEL-7): [`defer_hour`] rounds a quiet-hours end up to
//! the hour, where Django rounded it down and woke a user in a half-hour
//! time zone (Asia/Kolkata) 30 minutes early, deferring them again at once.

use chrono::{DateTime, Duration, LocalResult, NaiveTime, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use serde_json::Value;

/// Where a push comes from (`push_delivery_log.source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// An in-app notification that also goes out as push.
    Activity,
    /// An engagement nudge.
    Engagement,
    /// A team campaign.
    Campaign,
}

impl Source {
    /// The logged name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::Engagement => "engagement",
            Self::Campaign => "campaign",
        }
    }
}

/// `policy.zone`: the time zone `name`, Asia/Kolkata when unknown.
pub fn zone(name: Option<&str>) -> Tz {
    name.filter(|n| !n.is_empty()).and_then(|n| n.parse().ok()).unwrap_or(chrono_tz::Asia::Kolkata)
}

/// `in_quiet_hours` for local hour `hour`: quiet from `start` (inclusive)
/// to `end` (exclusive), across midnight when `start > end`; never when
/// they are equal.
pub fn in_quiet_hours(hour: u32, start: u32, end: u32) -> bool {
    match start.cmp(&end) {
        std::cmp::Ordering::Equal => false,
        std::cmp::Ordering::Less => start <= hour && hour < end,
        std::cmp::Ordering::Greater => hour >= start || hour < end,
    }
}

/// `quiet_ends_at`: when the quiet window around `now` ends in `tz` (`now`
/// when it is not quiet).
pub fn quiet_ends_at(now: DateTime<Utc>, tz: Tz, start: u32, end: u32) -> DateTime<Utc> {
    let local = now.with_timezone(&tz);
    if !in_quiet_hours(local.hour(), start, end) {
        return now;
    }
    let at = NaiveTime::from_hms_opt(end.min(23), 0, 0).unwrap_or(NaiveTime::MIN);
    let mut day = local.date_naive();
    for _ in 0..3 {
        let naive = day.and_time(at);
        let candidate = match tz.from_local_datetime(&naive) {
            LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t),
            // A skipped hour (a DST gap): an hour after the hour before it.
            LocalResult::None => {
                tz.from_local_datetime(&(naive - Duration::hours(1))).earliest().map(|t| t + Duration::hours(1))
            }
        };
        if let Some(candidate) = candidate.filter(|c| *c > local) {
            return candidate.with_timezone(&Utc);
        }
        day = day.succ_opt().unwrap_or(day);
    }
    now + Duration::days(1)
}

/// The hour a deferred push is queued for: `eta` rounded up to the hour
/// (W5-CEL-7), so no user is woken before their quiet hours end.
pub fn defer_hour(eta: DateTime<Utc>) -> DateTime<Utc> {
    let floor = eta.with_minute(0).and_then(|t| t.with_second(0)).and_then(|t| t.with_nanosecond(0)).unwrap_or(eta);
    if floor == eta { eta } else { floor + Duration::hours(1) }
}

/// `nudge_hour`: a stable local hour in `[start, end)` for `user_id`.
pub fn nudge_hour(user_id: &str, start: i64, end: i64) -> i64 {
    let span = (end - start).max(1);
    start + i64::from(platform::png::crc32(user_id.as_bytes())) % span
}

/// `fatigue_multiplier`: each unopened nudge in a row doubles the cooldown,
/// up to `max`.
pub fn fatigue_multiplier(unopened: u32, max: i64) -> i64 {
    2_i64.saturating_pow(unopened.min(62)).min(max.max(1))
}

/// What the sender knows about one recipient (`UserFacts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// `push_enabled`.
    pub push_enabled: bool,
    /// `engagement_enabled`.
    pub engagement_enabled: bool,
    /// `muted_categories`.
    pub muted: Vec<String>,
    /// Quiet hours start, local.
    pub quiet_start: u32,
    /// Quiet hours end, local.
    pub quiet_end: u32,
    /// The user's time zone name.
    pub timezone: String,
    /// Active devices.
    pub active_devices: i64,
    /// Pushes sent in the last 24 hours.
    pub sent_today: i64,
    /// Engagement pushes sent in the last 24 hours.
    pub engagement_sent_today: i64,
}

impl Facts {
    /// The defaults of `global` for a user with no preference row.
    pub fn defaults(global: &Value) -> Self {
        Self {
            push_enabled: true,
            engagement_enabled: true,
            muted: Vec::new(),
            quiet_start: hour(&global["default_quiet_start"], 22),
            quiet_end: hour(&global["default_quiet_end"], 8),
            timezone: global["default_timezone"].as_str().unwrap_or("Asia/Kolkata").to_owned(),
            active_devices: 0,
            sent_today: 0,
            engagement_sent_today: 0,
        }
    }
}

/// An hour setting (`int(...)`), `default` when unreadable.
fn hour(v: &Value, default: u32) -> u32 {
    u32::try_from(super::int(v, i64::from(default))).unwrap_or(default)
}

/// `policy.decide`'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Go ahead.
    Send,
    /// Send when the quiet hours end.
    Deferred(DateTime<Utc>),
    /// Not sent, logged with this status.
    Skip(&'static str),
}

/// How a delivery treats quiet hours and categories.
#[derive(Debug, Clone, Copy, Default)]
pub struct Checks<'a> {
    /// A category the user may have muted.
    pub category: Option<&'a str>,
    /// Whether quiet hours apply at all.
    pub respect_quiet_hours: bool,
    /// Whether a push in quiet hours waits instead of being skipped.
    pub defer_in_quiet_hours: bool,
}

/// `policy.decide`: whether to send one push to one user now; the first
/// failing check wins.
pub fn decide(facts: &Facts, source: Source, global: &Value, now: DateTime<Utc>, checks: Checks<'_>) -> Decision {
    if platform::py::truthy(&global["kill_switch"]) {
        return Decision::Skip("skipped_disabled");
    }
    let muted = checks.category.is_some_and(|c| !c.is_empty() && facts.muted.iter().any(|m| m == c));
    if !facts.push_enabled || (source == Source::Engagement && !facts.engagement_enabled) || muted {
        return Decision::Skip("skipped_pref");
    }
    if facts.active_devices <= 0 {
        return Decision::Skip("no_device");
    }
    if checks.respect_quiet_hours {
        let tz = zone(Some(&facts.timezone));
        if in_quiet_hours(now.with_timezone(&tz).hour(), facts.quiet_start, facts.quiet_end) {
            if checks.defer_in_quiet_hours {
                return Decision::Deferred(quiet_ends_at(now, tz, facts.quiet_start, facts.quiet_end));
            }
            return Decision::Skip("skipped_quiet");
        }
    }
    if facts.sent_today >= super::int(&global["daily_cap"], 6)
        || (source == Source::Engagement
            && facts.engagement_sent_today >= super::int(&global["engagement_daily_cap"], 1))
    {
        return Decision::Skip("skipped_cap");
    }
    Decision::Send
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
