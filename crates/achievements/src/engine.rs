//! The rule engine: whether a user meets an achievement's rule, and how far
//! along they are, from the [`Facts`] loaded once per evaluation
//! (`api/dashboard/achievement/rule_engine.py`).
//!
//! Each rule type reads one fact: `milestone` the wallet's karma or the
//! count of approved karma logs, `event` the approved logs of tasks of one
//! event, `task_completion` an approved log of one hashtag, and the types
//! no producer feeds (`ig_karma`, `skill`, `streak`, W2-IGA-32) their
//! aggregate tables. A rule's thresholds, reasons and percentages read as
//! Django's did. Conditions Django could not read (not an object, a
//! threshold that is not a number) make the rule ineligible with
//! [`BAD_CONDITIONS`]; Django failed with 500 for every user (W2-IGA-29).

use std::collections::HashMap;

use platform::py::to_str;
use serde_json::{Map, Value, json};

/// Every rule type the engine reads, the three new rules may use first
/// ([`WRITABLE`]).
pub const KINDS: [&str; 6] = ["milestone", "event", "task_completion", "ig_karma", "skill", "streak"];

/// The rule types a rule may be created or edited to: those with a producer
/// (Q9, W2-IGA-30, -32).
pub const WRITABLE: [&str; 3] = ["milestone", "event", "task_completion"];

/// The reason of a rule whose conditions cannot be read.
pub const BAD_CONDITIONS: &str = "Invalid rule conditions";

/// What one user has done, as the rules read it.
#[derive(Debug, Default, Clone)]
pub struct Facts {
    /// The wallet's karma.
    pub karma: i64,
    /// Approved karma logs: (task hashtag, task event, count).
    pub logs: Vec<(Option<String>, Option<String>, i64)>,
    /// Approved karma logs whose task is gone: counted in the total only.
    pub orphans: i64,
    /// Karma per interest group (`user_ig_karma`).
    pub ig_karma: HashMap<String, i64>,
    /// Completed tasks per skill (`user_skill_progress`).
    pub skills: HashMap<String, i64>,
    /// Current streak per type (`user_streak`).
    pub streaks: HashMap<String, i64>,
}

impl Facts {
    /// Approved karma logs, whatever their task.
    pub fn total_tasks(&self) -> i64 {
        self.orphans + self.logs.iter().map(|(.., n)| n).sum::<i64>()
    }
}

/// An active rule and its achievement.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Rule {
    /// The achievement.
    pub achievement_id: String,
    /// Its name.
    pub achievement_name: String,
    /// The rule's version.
    pub version: i32,
    /// `milestone`, `event`, `task_completion`, `ig_karma`, `skill` or `streak`.
    pub rule_type: String,
    /// The type's thresholds.
    pub conditions: platform::json_text::JsonText,
}

/// One rule's verdict for one user.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// The achievement.
    pub achievement_id: String,
    /// Its name.
    pub achievement_name: String,
    /// Whether the user meets the rule.
    pub eligible: bool,
    /// The version that decided (0 for an admin grant).
    pub rule_version: i32,
    /// Why, as Django worded it.
    pub reason: String,
    /// `{current, required, percentage, <the condition>}`, or `{}`.
    pub progress: Value,
    /// Whether the user already holds the achievement.
    pub claimed: bool,
}

impl Outcome {
    /// An admin's grant to claim an achievement no rule covers.
    pub fn granted(achievement_id: String, achievement_name: String) -> Self {
        Self {
            achievement_id,
            achievement_name,
            eligible: true,
            rule_version: 0,
            reason: "Manually granted".into(),
            progress: json!({}),
            claimed: false,
        }
    }
}

/// Equality as Django's `_ci_equal`: text compared case-insensitively, and
/// a missing value only equals a missing one.
///
/// ```
/// use achievements::engine::ci_equal;
/// use serde_json::json;
/// assert!(ci_equal(Some("WebDev"), &json!("webdev")) && ci_equal(None, &json!(null)));
/// assert!(!ci_equal(None, &json!("x")) && !ci_equal(Some("x"), &json!(null)) && ci_equal(Some("5"), &json!(5)));
/// ```
pub fn ci_equal(stored: Option<&str>, wanted: &Value) -> bool {
    match (stored, wanted) {
        (None, Value::Null) => true,
        (None, _) | (Some(_), Value::Null) => false,
        (Some(s), w) => s.to_lowercase() == to_str(w).to_lowercase(),
    }
}

/// A threshold as Python compares it: a number, `None` when it is not one.
fn number(v: &Value) -> Option<f64> {
    v.as_f64().filter(|_| v.is_number())
}

/// `min(100, int(current / required * 100)) if required else 100`.
///
/// ```
/// use achievements::engine::percentage;
/// assert_eq!((percentage(5, 10.0), percentage(30, 10.0), percentage(1, 3.0), percentage(4, 0.0)), (50, 100, 33, 100));
/// assert_eq!(percentage(5, -1.0), -500);
/// ```
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
pub fn percentage(current: i64, required: f64) -> i64 {
    if required == 0.0 {
        return 100;
    }
    ((current as f64 / required * 100.0).trunc() as i64).min(100)
}

/// `rule` judged on `facts`.
pub fn evaluate(rule: &Rule, facts: &Facts) -> Outcome {
    let verdict = match rule.conditions.0.as_object() {
        _ if !KINDS.contains(&rule.rule_type.as_str()) => Ok(unknown(&rule.rule_type)),
        Some(c) => judge(&rule.rule_type, c, facts),
        None => Err(BAD_CONDITIONS.to_owned()),
    };
    let (eligible, reason, progress) = match verdict {
        Ok(v) => v,
        Err(reason) => (false, reason, json!({})),
    };
    Outcome {
        achievement_id: rule.achievement_id.clone(),
        achievement_name: rule.achievement_name.clone(),
        eligible,
        rule_version: rule.version,
        reason,
        progress,
        claimed: false,
    }
}

type Verdict = Result<(bool, String, Value), String>;

/// A threshold rule: `label` builds the reason from current and required.
fn threshold(
    current: i64,
    c: &Map<String, Value>,
    key: &str,
    default: i64,
    named: (&str, Value),
    label: impl Fn(i64, &str) -> String,
) -> Verdict {
    let required = c.get(key).cloned().unwrap_or_else(|| json!(default));
    let wanted = number(&required).ok_or_else(|| BAD_CONDITIONS.to_owned())?;
    #[allow(clippy::cast_precision_loss)]
    let eligible = current as f64 >= wanted;
    let mut progress = json!({"current": current, "required": required, "percentage": percentage(current, wanted)});
    progress[named.0] = named.1;
    Ok((eligible, label(current, &to_str(&required)), progress))
}

fn judge(rule_type: &str, c: &Map<String, Value>, facts: &Facts) -> Verdict {
    let get = |key: &str| c.get(key).cloned().unwrap_or(Value::Null);
    match rule_type {
        "task_completion" => {
            let hashtag = get("task_hashtag");
            let done = facts.logs.iter().any(|(tag, ..)| ci_equal(tag.as_deref(), &hashtag));
            let reason = format!("Task Completion: {}", to_str(&hashtag));
            let progress = json!({"current": i64::from(done), "required": 1, "percentage": if done { 100 } else { 0 },
                                  "task_hashtag": hashtag});
            Ok((done, reason, progress))
        }
        "milestone" => {
            let kind = c.get("milestone_type").cloned().unwrap_or_else(|| json!("total_karma"));
            let current = match kind.as_str() {
                Some("total_karma") => facts.karma,
                Some("total_tasks") => facts.total_tasks(),
                _ => 0,
            };
            let name = to_str(&kind);
            threshold(current, c, "required_value", 0, ("milestone_type", kind), |n, r| format!("{name}: {n}/{r}"))
        }
        "event" => {
            let event = get("event_name");
            let current = facts.logs.iter().filter(|(_, e, _)| ci_equal(e.as_deref(), &event)).map(|(.., n)| n).sum();
            threshold(current, c, "required_attendance", 1, ("event_name", event), |n, r| {
                format!("Event Attendance: {n}/{r}")
            })
        }
        "ig_karma" => {
            let ig = get("ig_id");
            let current = facts.ig_karma.get(&to_str(&ig)).copied().unwrap_or(0);
            threshold(current, c, "required_karma", 0, ("ig_id", ig), |n, r| format!("IG Karma: {n}/{r}"))
        }
        "skill" => {
            let skill = get("skill_id");
            let current = facts.skills.get(&to_str(&skill)).copied().unwrap_or(0);
            threshold(current, c, "required_tasks", 0, ("skill_id", skill), |n, r| format!("Skill Tasks: {n}/{r}"))
        }
        "streak" => {
            let kind = c.get("streak_type").cloned().unwrap_or_else(|| json!("daily_task"));
            let current = facts.streaks.get(&to_str(&kind)).copied().unwrap_or(0);
            threshold(current, c, "required_streak", 0, ("streak_type", kind), |n, r| format!("Streak: {n}/{r} days"))
        }
        other => Ok(unknown(other)),
    }
}

/// A rule type the engine does not read: never eligible.
fn unknown(rule_type: &str) -> (bool, String, Value) {
    (false, format!("Unknown rule type: {rule_type}"), json!({}))
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
