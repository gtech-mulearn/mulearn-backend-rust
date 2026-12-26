//! The bulk check: Django's `bulk_check_and_issue_achievements`
//! (mu_celery/achievement_tasks.py:527-587), which `bulk-claim/` queues and
//! the worker runs.
//!
//! The users with approved karma updated in the range ([`active_users`])
//! get every achievement they are eligible for and do not hold: each active
//! rule they meet, then the pending admin grants no rule covers (Django's
//! `get_eligible_achievements`), issued with source [`SOURCE`] by the
//! caller's actor ([`issue_eligible`]). Django evaluated one user at a time
//! (2 queries, one evaluation per open rule and 4 writes per issue); here a
//! batch of users costs a fixed handful of queries: their holdings, their
//! grants, their facts ([`crate::facts::load_many`]) and the multi-row issue.
//! As in Django, issuing a granted achievement leaves its grant pending.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;

use chrono::NaiveDate;
use platform::sql::fetch_in;
use sqlx::MySqlConnection;

use crate::engine::{Rule, evaluate};
use crate::facts::{Needs, load_many};
use crate::issue::{Issue, issue_many};

/// The audit source of a bulk issue.
pub const SOURCE: &str = "bulk_sync";

/// The users with an approved karma log whose `updated_at` (UTC) falls on a
/// day of `from..=to`, in id order.
///
/// # Errors
/// A failed query.
pub async fn active_users(conn: &mut MySqlConnection, from: NaiveDate, to: NaiveDate) -> sqlx::Result<Vec<String>> {
    let start = from.and_hms_opt(0, 0, 0).unwrap_or_default();
    let end = to.succ_opt().unwrap_or(to).and_hms_opt(0, 0, 0).unwrap_or_default();
    sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM karma_activity_log \
         WHERE appraiser_approved = 1 AND updated_at >= ? AND updated_at < ? ORDER BY user_id",
    )
    .bind(start)
    .bind(end)
    .fetch_all(conn)
    .await
}

/// The achievements each of `users` holds.
async fn held(conn: &mut MySqlConnection, users: &[&str]) -> sqlx::Result<HashMap<String, HashSet<String>>> {
    let rows: Vec<(String, String)> = fetch_in(
        conn,
        "SELECT user_id, achievement_id FROM user_achievements_log WHERE user_id IN ({ids})",
        &[],
        users,
    )
    .await?;
    let mut all: HashMap<String, HashSet<String>> = HashMap::new();
    for (user, achievement) in rows {
        all.entry(user).or_default().insert(achievement);
    }
    Ok(all)
}

/// The pending admin grants of `users`, as `(user, achievement)` pairs in
/// user then achievement order.
async fn grants(conn: &mut MySqlConnection, users: &[&str]) -> sqlx::Result<Vec<(String, String)>> {
    fetch_in(
        conn,
        "SELECT user_id, achievement_id FROM achievement_eligibility_grant \
         WHERE status = 'pending' AND user_id IN ({ids}) ORDER BY user_id, achievement_id",
        &[],
        users,
    )
    .await
}

/// What each user of a batch is owed: `(user, achievement, rule version)`,
/// once per pair, rules first in their order, then the grants no rule
/// covers (version 0), leaving out what the user holds.
///
/// ```
/// use std::collections::{HashMap, HashSet};
/// use achievements::engine::{Facts, Rule};
/// let rule = |a: &str, n: i64| Rule { achievement_id: a.into(), achievement_name: a.into(), version: 2,
///     rule_type: "milestone".into(), conditions: platform::json_text::JsonText(serde_json::json!({"required_value": n})) };
/// let rules = [rule("a", 10), rule("b", 99), rule("a", 5)];
/// let facts = HashMap::from([("u".to_owned(), Facts { karma: 50, ..Facts::default() })]);
/// let held = HashMap::from([("u".to_owned(), HashSet::from(["c".to_owned()]))]);
/// let grants = [("u".to_owned(), "c".to_owned()), ("u".to_owned(), "d".to_owned()), ("u".to_owned(), "b".to_owned())];
/// let owed = achievements::sync::owed(&["u"], &rules, &facts, &held, &grants);
/// assert_eq!(owed, [("u".to_owned(), "a".to_owned(), 2), ("u".to_owned(), "d".to_owned(), 0)]);
/// ```
pub fn owed<F: BuildHasher, H: BuildHasher, A: BuildHasher>(
    users: &[&str],
    rules: &[Rule],
    facts: &HashMap<String, crate::engine::Facts, F>,
    held: &HashMap<String, HashSet<String, A>, H>,
    grants: &[(String, String)],
) -> Vec<(String, String, i32)> {
    let holds = |user: &str, achievement: &str| held.get(user).is_some_and(|h| h.contains(achievement));
    let ruled: HashSet<&str> = rules.iter().map(|r| r.achievement_id.as_str()).collect();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::new();
    for user in users {
        let Some(f) = facts.get(*user) else { continue };
        for rule in rules {
            if holds(user, &rule.achievement_id) || seen.contains(&((*user).to_owned(), rule.achievement_id.clone())) {
                continue;
            }
            let outcome = evaluate(rule, f);
            if outcome.eligible {
                seen.insert(((*user).to_owned(), rule.achievement_id.clone()));
                out.push(((*user).to_owned(), rule.achievement_id.clone(), outcome.rule_version));
            }
        }
    }
    for (user, achievement) in grants {
        if ruled.contains(achievement.as_str())
            || holds(user, achievement)
            || !seen.insert((user.clone(), achievement.clone()))
        {
            continue;
        }
        out.push((user.clone(), achievement.clone(), 0));
    }
    out
}

/// Issues to each of `users` (whose user rows the caller holds locked)
/// every achievement it is owed under the active `rules` ([`owed`]), by
/// `by`; returns how many were issued.
///
/// # Errors
/// A failed query.
pub async fn issue_eligible(
    conn: &mut MySqlConnection,
    users: &[&str],
    rules: &[Rule],
    by: Option<&str>,
) -> sqlx::Result<usize> {
    let held = held(&mut *conn, users).await?;
    let facts = load_many(&mut *conn, users, &Needs::of(rules.iter().map(|r| r.rule_type.as_str()))).await?;
    let grants = grants(&mut *conn, users).await?;
    let owed = owed(users, rules, &facts, &held, &grants);
    let issues: Vec<Issue<'_>> = owed
        .iter()
        .map(|(user, achievement, rule_version)| Issue {
            user,
            achievement,
            rule_version: *rule_version,
            source: SOURCE,
            by,
        })
        .collect();
    issue_many(conn, &issues).await?;
    Ok(issues.len())
}
