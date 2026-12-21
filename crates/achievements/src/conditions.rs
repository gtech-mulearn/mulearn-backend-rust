//! What a rule may be written as: a [`WRITABLE`] type and conditions its
//! type can read (owner ruling Q9, W2-IGA-29, -30). Django stored any type
//! and any conditions, and a rule it could not read failed every user's
//! eligibility check.
//!
//! The dashboard's rule form sends these conditions:
//!
//! | Type | Conditions |
//! |---|---|
//! | `milestone` | `milestone_type` (`total_karma` or `total_tasks`), `required_value` ≥ 0 |
//! | `event` | `event_name`, `required_attendance` ≥ 1 |
//! | `task_completion` | `task_hashtag` |
//!
//! A threshold left out takes the engine's default; other keys are kept.

use platform::py;
use serde_json::{Map, Value};

use crate::engine::WRITABLE;

/// Django's refusal of conditions that are not an object.
pub const NOT_OBJECT: &str = "conditions must be a JSON object.";

/// Django's refusal of a rule type outside the choices, listing ours.
///
/// ```
/// use achievements::conditions::bad_type;
/// use serde_json::json;
/// assert_eq!(
///     bad_type(&json!("streak")),
///     "Invalid rule_type 'streak'. Valid choices: milestone, event, task_completion"
/// );
/// ```
pub fn bad_type(rule_type: &Value) -> String {
    format!("Invalid rule_type '{}'. Valid choices: {}", py::to_str(rule_type), WRITABLE.join(", "))
}

/// The rule type a body sends, when it is one a rule may be written as.
///
/// # Errors
/// [`bad_type`].
pub fn writable(rule_type: &Value) -> Result<&'static str, String> {
    rule_type.as_str().and_then(|t| WRITABLE.into_iter().find(|w| *w == t)).ok_or_else(|| bad_type(rule_type))
}

/// Checks `conditions` for a rule of `rule_type`. Types no rule may be
/// written as any more only need an object, so their old rules stay
/// editable.
///
/// # Errors
/// The refusal text.
pub fn check(rule_type: &str, conditions: &Value) -> Result<(), String> {
    let Some(c) = conditions.as_object() else {
        return Err(NOT_OBJECT.to_owned());
    };
    match rule_type {
        "milestone" => {
            let kind = c.get("milestone_type").and_then(Value::as_str);
            if !matches!(kind, Some("total_karma" | "total_tasks")) {
                return Err(invalid(rule_type, "milestone_type must be total_karma or total_tasks"));
            }
            at_least(rule_type, c, "required_value", 0.0)
        }
        "event" => {
            named(rule_type, c, "event_name")?;
            at_least(rule_type, c, "required_attendance", 1.0)
        }
        "task_completion" => named(rule_type, c, "task_hashtag"),
        _ => Ok(()),
    }
}

fn invalid(rule_type: &str, detail: &str) -> String {
    format!("Invalid conditions for {rule_type}: {detail}")
}

/// `key` holds a string with something in it.
fn named(rule_type: &str, c: &Map<String, Value>, key: &str) -> Result<(), String> {
    match c.get(key).and_then(Value::as_str) {
        Some(s) if !s.trim().is_empty() => Ok(()),
        _ => Err(invalid(rule_type, &format!("{key} is required"))),
    }
}

/// `key`, when sent, is a number of at least `min`.
fn at_least(rule_type: &str, c: &Map<String, Value>, key: &str, min: f64) -> Result<(), String> {
    match c.get(key) {
        None => Ok(()),
        Some(v) if v.as_f64().is_some_and(|n| n >= min) => Ok(()),
        Some(_) => Err(invalid(rule_type, &format!("{key} must be a number of at least {min}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_types_with_a_producer_are_written() {
        for t in WRITABLE {
            assert_eq!(writable(&json!(t)), Ok(t));
        }
        for t in [json!("ig_karma"), json!("skill"), json!("streak"), json!("Milestone"), json!(1), json!(null)] {
            assert_eq!(writable(&t), Err(bad_type(&t)), "{t}");
        }
        assert_eq!(bad_type(&json!(1)), "Invalid rule_type '1'. Valid choices: milestone, event, task_completion");
    }

    #[test]
    fn conditions_must_be_readable_by_their_type() {
        let ok = [
            ("milestone", json!({"milestone_type": "total_karma", "required_value": 0})),
            ("milestone", json!({"milestone_type": "total_tasks", "required_value": 2.5, "note": "kept"})),
            ("milestone", json!({"milestone_type": "total_tasks"})),
            ("event", json!({"event_name": "Hacktober", "required_attendance": 1})),
            ("event", json!({"event_name": "x"})),
            ("task_completion", json!({"task_hashtag": "#cl-ai"})),
            ("streak", json!({"anything": "goes"})),
            ("ig_karma", json!({})),
        ];
        for (t, c) in ok {
            assert_eq!(check(t, &c), Ok(()), "{t} {c}");
        }
        let refused = [
            ("milestone", json!([1]), NOT_OBJECT.to_owned()),
            ("streak", json!("{}"), NOT_OBJECT.to_owned()),
            (
                "milestone",
                json!({"required_value": 1}),
                invalid("milestone", "milestone_type must be total_karma or total_tasks"),
            ),
            (
                "milestone",
                json!({"milestone_type": "karma"}),
                invalid("milestone", "milestone_type must be total_karma or total_tasks"),
            ),
            (
                "milestone",
                json!({"milestone_type": "total_karma", "required_value": -1}),
                invalid("milestone", "required_value must be a number of at least 0"),
            ),
            (
                "milestone",
                json!({"milestone_type": "total_karma", "required_value": "5"}),
                invalid("milestone", "required_value must be a number of at least 0"),
            ),
            ("event", json!({"event_name": " "}), invalid("event", "event_name is required")),
            ("event", json!({"event_name": 3}), invalid("event", "event_name is required")),
            (
                "event",
                json!({"event_name": "x", "required_attendance": 0}),
                invalid("event", "required_attendance must be a number of at least 1"),
            ),
            ("task_completion", json!({}), invalid("task_completion", "task_hashtag is required")),
        ];
        for (t, c, why) in refused {
            assert_eq!(check(t, &c), Err(why), "{t} {c}");
        }
    }
}
