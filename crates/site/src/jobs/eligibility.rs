//! Job eligibility for a learner (Django `check_job_eligibility`, PRD §5.3):
//! every rule of the job with whether the learner meets it, so the page can
//! show it before they apply.
//!
//! | Rule | Met when | Message when not met |
//! |---|---|---|
//! | `min_karma` | karma ≥ value | `Insufficient Karma. Minimum {value} required.` |
//! | `max_karma` | karma ≤ value | `Exceeds Karma limit. Maximum {value} allowed.` |
//! | `min_level` | level ≥ value | `Insufficient Level. Minimum Level {value} required.` |
//! | `max_level` | level ≤ value | `Exceeds Level limit. Maximum Level {value} allowed.` |
//! | `skill` | the learner has progress in the skill | `Requires the '{skill name, else value}' skill.` |
//! | any other | always | none |
//!
//! Karma is the wallet's (0 without one) and the level is the level's order
//! (0 without a level). A number rule whose value is not an integer is not
//! met: Django's `int(value)` raised and the whole job list answered 500
//! (W1-B41).

use std::collections::{HashMap, HashSet};

use platform::pagination::py_int;
use serde_json::{Value, json};
use sqlx::MySqlPool;

/// What the rules are checked against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Learner {
    /// Wallet karma.
    pub karma: i64,
    /// Order of the learner's level.
    pub level: i64,
    /// Skill ids with progress, lower case.
    pub skills: HashSet<String>,
    /// Skill names by lower-case id.
    pub skill_names: HashMap<String, String>,
}

/// One rule's result: met, and the message when not.
///
/// ```
/// use site::jobs::eligibility::{Learner, evaluate};
/// let l = Learner { karma: 120, level: 3, ..Learner::default() };
/// assert_eq!(evaluate("min_karma", "100", &l), (true, None));
/// assert_eq!(evaluate("max_level", " 2 ", &l),
///            (false, Some("Exceeds Level limit. Maximum Level  2  allowed.".into())));
/// assert_eq!(evaluate("min_level", "two", &l).0, false);
/// assert_eq!(evaluate("degree", "B.Tech", &l), (true, None));
/// assert_eq!(evaluate("skill", "sk-1", &l), (false, Some("Requires the 'sk-1' skill.".into())));
/// ```
pub fn evaluate(rule_type: &str, value: &str, l: &Learner) -> (bool, Option<String>) {
    let number = py_int(value);
    let (met, message) = match rule_type {
        "min_karma" => (number.is_some_and(|n| i128::from(l.karma) >= n), "Insufficient Karma. Minimum {} required."),
        "max_karma" => (number.is_some_and(|n| i128::from(l.karma) <= n), "Exceeds Karma limit. Maximum {} allowed."),
        "min_level" => {
            (number.is_some_and(|n| i128::from(l.level) >= n), "Insufficient Level. Minimum Level {} required.")
        }
        "max_level" => {
            (number.is_some_and(|n| i128::from(l.level) <= n), "Exceeds Level limit. Maximum Level {} allowed.")
        }
        "skill" => {
            let id = value.to_ascii_lowercase();
            let name = l.skill_names.get(&id).map_or(value, String::as_str);
            return if l.skills.contains(&id) {
                (true, None)
            } else {
                (false, Some(format!("Requires the '{name}' skill.")))
            };
        }
        _ => return (true, None),
    };
    (met, (!met).then(|| message.replace("{}", value)))
}

/// `{eligible, rules: [{rule_type, rule_value, met, message}]}` for a job's
/// rules (`(rule_type, rule_value)` in order); eligible when every rule is met.
pub fn check(rules: &[(&str, &str)], l: &Learner) -> Value {
    let results: Vec<Value> = rules
        .iter()
        .map(|(kind, value)| {
            let (met, message) = evaluate(kind, value, l);
            json!({ "rule_type": kind, "rule_value": value, "met": met, "message": message })
        })
        .collect();
    let eligible = results.iter().all(|r| r["met"] == true);
    json!({ "eligible": eligible, "rules": results })
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// The learner's karma, level and the skills the rules name. Skill ids
/// match ignoring ASCII case, as the column's collation does for ids.
///
/// # Errors
/// A failed query.
pub async fn learner(pool: &MySqlPool, user_id: &str, skill_ids: &[&str]) -> sqlx::Result<Learner> {
    let karma = sqlx::query_scalar::<_, i64>("SELECT karma FROM wallet WHERE user_id = ? ORDER BY id LIMIT 1")
        .bind(user_id)
        .fetch_optional(pool);
    let level = sqlx::query_scalar::<_, Option<i32>>(
        "SELECT lv.level_order FROM user_lvl_link l LEFT JOIN level lv ON lv.id = l.level_id
         WHERE l.user_id = ? ORDER BY l.id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool);
    let skills = async {
        if skill_ids.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let list = marks(skill_ids.len());
        let sql =
            format!("SELECT DISTINCT skill_id FROM user_skill_progress WHERE user_id = ? AND skill_id IN ({list})");
        let mut done = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql)).bind(user_id);
        let sql = format!("SELECT id, name FROM skill WHERE id IN ({list}) ORDER BY id DESC");
        let mut names = sqlx::query_as::<_, (String, String)>(sqlx::AssertSqlSafe(sql));
        for id in skill_ids {
            done = done.bind(*id);
            names = names.bind(*id);
        }
        tokio::try_join!(done.fetch_all(pool), names.fetch_all(pool))
    };
    let (karma, level, (done, names)) = tokio::try_join!(karma, level, skills)?;
    Ok(Learner {
        karma: karma.unwrap_or(0),
        level: level.flatten().map_or(0, i64::from),
        skills: done.iter().map(|s| s.to_ascii_lowercase()).collect(),
        // Lowest id last, so it wins as Django's `.first()`.
        skill_names: names.into_iter().map(|(id, name)| (id.to_ascii_lowercase(), name)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn skill_rules_use_the_skill_name() {
        let l = Learner {
            skills: HashSet::from(["sk-a".to_owned()]),
            skill_names: HashMap::from([("sk-b".to_owned(), "Rust".to_owned())]),
            ..Learner::default()
        };
        assert_eq!(evaluate("skill", "SK-A", &l), (true, None));
        assert_eq!(evaluate("skill", "sk-b", &l), (false, Some("Requires the 'Rust' skill.".into())));
    }

    #[test]
    fn no_rules_is_eligible() {
        assert_eq!(check(&[], &Learner::default()), json!({"eligible": true, "rules": []}));
    }

    proptest! {
        /// Eligible exactly when every rule is met; a message exactly when not met.
        #[test]
        fn eligible_iff_all_met(karma in -5i64..500, level in 0i64..10,
                                rules in proptest::collection::vec((0usize..6, -10i64..600), 0..6)) {
            const KINDS: [&str; 6] = ["min_karma", "max_karma", "min_level", "max_level", "skill", "degree"];
            let l = Learner { karma, level, ..Learner::default() };
            let values: Vec<String> = rules.iter().map(|(_, v)| v.to_string()).collect();
            let pairs: Vec<(&str, &str)> = rules.iter().zip(&values).map(|((k, _), v)| (KINDS[*k], v.as_str())).collect();
            let out = check(&pairs, &l);
            let rows = out["rules"].as_array().unwrap();
            prop_assert_eq!(out["eligible"].as_bool().unwrap(), rows.iter().all(|r| r["met"] == true));
            for r in rows {
                prop_assert_eq!(r["met"] == true, r["message"].is_null());
            }
        }

        /// A number rule with a value that is not an integer is never met.
        #[test]
        fn non_integer_values_are_not_met(text in "[a-z.]{1,6}", karma in any::<i64>()) {
            let l = Learner { karma, ..Learner::default() };
            for kind in ["min_karma", "max_karma", "min_level", "max_level"] {
                prop_assert!(!evaluate(kind, &text, &l).0);
            }
        }
    }
}
