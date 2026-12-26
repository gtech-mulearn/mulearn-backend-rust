//! The pure half of Django's `api/push/engine.py`: `Candidate`, `History`,
//! `select`, `unopened_streak`, `streak_days` and `comeback_tier`.

use std::collections::{BTreeMap, HashSet};
use std::hash::BuildHasher;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde_json::Value;

use super::super::deliver::Message;
use super::super::{int, policy};

/// The placeholder values of one person's copy (`RULE_PLACEHOLDERS`):
/// text or whole numbers, by placeholder name.
pub type Values = BTreeMap<&'static str, Value>;

/// Each user's candidates, in rule order.
pub type Found = BTreeMap<String, Vec<Candidate>>;

/// One nudge a rule would send one user (`Candidate`).
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The rule key (`MEETING_SOON`, ...).
    pub rule: &'static str,
    /// The rule's weight.
    pub weight: i64,
    /// Urgent candidates ignore the cooldown.
    pub urgent: bool,
    /// The message (the default version until [`super::variants::apply_variants`]).
    pub message: Message,
    /// The dedupe key.
    pub dedupe_key: String,
    /// Its placeholder values.
    pub values: Values,
}

/// A user's recent engagement pushes (`History`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    /// When the newest one was sent.
    pub last_sent_at: Option<DateTime<Utc>>,
    /// How many of the newest in a row were never opened.
    pub unopened_in_a_row: u32,
}

/// Python's `float(value)` of a setting: a number or numeric text, else
/// `default`.
pub fn float(value: &Value, default: f64) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(default),
        Value::String(s) => s.trim().parse().unwrap_or(default),
        Value::Bool(b) => f64::from(u8::from(*b)),
        _ => default,
    }
}

/// `select`: at most one candidate per user.
///
/// Urgent candidates always compete (score `weight + 1000`). Non-urgent
/// ones are dropped while the user is inside their fatigue-scaled cooldown
/// (the rule's `cooldown_hours`, default 24, times
/// [`policy::fatigue_multiplier`] capped at `max_backoff_days`) and score
/// `weight / multiplier`. The first of equal scores wins.
pub fn select(
    candidates: Found,
    history: &BTreeMap<String, History>,
    config: &Value,
    now: DateTime<Utc>,
) -> BTreeMap<String, Candidate> {
    let max_mult = int(&config["global"]["max_backoff_days"], 14).max(1);
    let mut chosen = BTreeMap::new();
    for (user, cands) in candidates {
        let h = history.get(&user).cloned().unwrap_or_default();
        let mult = policy::fatigue_multiplier(h.unopened_in_a_row, max_mult);
        let mut best: Option<(Candidate, f64)> = None;
        for c in cands {
            let score = if c.urgent {
                c.weight as f64 + 1000.0
            } else {
                let base_hours = float(&config["rules"][c.rule]["cooldown_hours"], 24.0);
                if h.last_sent_at.is_some_and(|last| in_cooldown(now - last, base_hours * mult as f64)) {
                    continue;
                }
                c.weight as f64 / mult as f64
            };
            if best.as_ref().is_none_or(|(_, top)| score > *top) {
                best = Some((c, score));
            }
        }
        if let Some((c, _)) = best {
            chosen.insert(user, c);
        }
    }
    chosen
}

/// Whether `elapsed` is shorter than `hours` (`timedelta(hours=...)`).
fn in_cooldown(elapsed: Duration, hours: f64) -> bool {
    let micros = elapsed.num_microseconds().unwrap_or(i64::MAX) as f64;
    micros < hours * 3_600_000_000.0
}

/// `unopened_streak`: the leading run of unopened pushes, newest first
/// (`[None, None, t, None]` gives 2).
pub fn unopened_streak<T>(opened: &[Option<T>]) -> u32 {
    u32::try_from(opened.iter().take_while(|o| o.is_none()).count()).unwrap_or(u32::MAX)
}

/// `streak_days`: consecutive days with activity ending yesterday (0 if
/// none).
pub fn streak_days<S: BuildHasher>(active: &HashSet<NaiveDate, S>, today: NaiveDate) -> i64 {
    let mut n = 0;
    let mut day = today.pred_opt();
    while let Some(d) = day.filter(|d| active.contains(d)) {
        n += 1;
        day = d.pred_opt();
    }
    n
}

/// `comeback_tier`: the largest tier `days_away` has reached.
pub fn comeback_tier(days_away: f64, tiers: &[i64]) -> Option<i64> {
    tiers.iter().copied().filter(|t| days_away >= *t as f64).max()
}

#[cfg(test)]
#[path = "select_tests.rs"]
mod tests;
