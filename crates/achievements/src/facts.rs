//! Loading what the rules read for one user or a batch of users ([`Facts`])
//! and the rules themselves: at most five queries per evaluation, whatever
//! the number of rules or users, each only when an active rule reads it
//! (Django queried the aggregate tables once per distinct condition and
//! user).

use std::collections::HashMap;

use platform::sql::fetch_in;
use sqlx::MySqlConnection;

use crate::engine::{Facts, Rule};

/// The active rules with their achievements, in id order: Django's
/// unordered scan of `idx_rule_active`.
pub const ACTIVE: &str = "SELECT r.achievement_id, a.name AS achievement_name, r.version, r.rule_type,
            CAST(r.conditions AS CHAR) AS conditions
     FROM achievement_rule r JOIN achievement a ON a.id = r.achievement_id
     WHERE r.is_active = 1 ORDER BY r.id";

/// Every active rule.
///
/// # Errors
/// A failed query.
pub async fn active_rules(conn: &mut MySqlConnection) -> sqlx::Result<Vec<Rule>> {
    sqlx::query_as(ACTIVE).fetch_all(conn).await
}

/// The newest active rule of `achievement`.
///
/// # Errors
/// A failed query.
pub async fn rule_of(conn: &mut MySqlConnection, achievement: &str) -> sqlx::Result<Option<Rule>> {
    sqlx::query_as(
        "SELECT r.achievement_id, a.name AS achievement_name, r.version, r.rule_type,
            CAST(r.conditions AS CHAR) AS conditions
         FROM achievement_rule r JOIN achievement a ON a.id = r.achievement_id
         WHERE r.achievement_id = ? AND r.is_active = 1 ORDER BY r.version DESC LIMIT 1",
    )
    .bind(achievement)
    .fetch_optional(conn)
    .await
}

/// Which facts a set of rules reads.
#[expect(clippy::struct_excessive_bools, reason = "one flag per fact table, each read on its own")]
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Needs {
    /// The wallet (`milestone`).
    pub wallet: bool,
    /// The approved karma logs (`milestone`, `event`, `task_completion`).
    pub logs: bool,
    /// `user_ig_karma`.
    pub ig_karma: bool,
    /// `user_skill_progress`.
    pub skills: bool,
    /// `user_streak`.
    pub streaks: bool,
}

impl Needs {
    /// What `rules` read.
    ///
    /// ```
    /// use achievements::facts::Needs;
    /// let needs = Needs::of(["event", "streak", "badge"]);
    /// assert!(needs.logs && needs.streaks && !needs.wallet && !needs.ig_karma && !needs.skills);
    /// assert_eq!(Needs::of([]), Needs::default());
    /// ```
    pub fn of<'a>(rule_types: impl IntoIterator<Item = &'a str>) -> Self {
        let mut n = Self::default();
        for t in rule_types {
            match t {
                "milestone" => (n.wallet, n.logs) = (true, true),
                "event" | "task_completion" => n.logs = true,
                "ig_karma" => n.ig_karma = true,
                "skill" => n.skills = true,
                "streak" => n.streaks = true,
                _ => {}
            }
        }
        n
    }
}

/// The (user, key, value) rows of one aggregate table for `users`, by user.
async fn pairs(
    conn: &mut MySqlConnection,
    sql: &'static str,
    users: &[&str],
    all: &mut HashMap<String, Facts>,
    field: fn(&mut Facts) -> &mut HashMap<String, i64>,
) -> sqlx::Result<()> {
    let rows: Vec<(String, String, Option<i64>)> = fetch_in(conn, sql, &[], users).await?;
    for (user, key, value) in rows {
        if let Some(facts) = all.get_mut(&user) {
            field(facts).insert(key, value.unwrap_or(0));
        }
    }
    Ok(())
}

/// One group of a user's approved logs: user, hashtag, event, whether the
/// task is gone, and how many.
type LogRow = (String, Option<String>, Option<String>, bool, i64);

/// What `user` has done, as far as `needs` asks.
///
/// # Errors
/// A failed query.
pub async fn load(conn: &mut MySqlConnection, user: &str, needs: &Needs) -> sqlx::Result<Facts> {
    Ok(load_many(conn, &[user], needs).await?.remove(user).unwrap_or_default())
}

/// [`load`] for many users at once, by user id: still at most five
/// queries, each over the whole set (the bulk check's batches).
///
/// # Errors
/// A failed query.
pub async fn load_many(
    conn: &mut MySqlConnection,
    users: &[&str],
    needs: &Needs,
) -> sqlx::Result<HashMap<String, Facts>> {
    let mut all: HashMap<String, Facts> = users.iter().map(|u| ((*u).to_owned(), Facts::default())).collect();
    if needs.wallet {
        let rows: Vec<(String, Option<i64>)> =
            fetch_in(&mut *conn, "SELECT user_id, karma FROM wallet WHERE user_id IN ({ids})", &[], users).await?;
        for (user, karma) in rows {
            if let Some(facts) = all.get_mut(&user) {
                facts.karma = karma.unwrap_or(0);
            }
        }
    }
    if needs.logs {
        // A log whose task is gone counts towards the total only, as Django's
        // inner join left it out of the summary.
        let rows: Vec<LogRow> = fetch_in(
            &mut *conn,
            "SELECT k.user_id, t.hashtag, t.event, t.id IS NULL, COUNT(*) FROM karma_activity_log k
             LEFT JOIN task_list t ON t.id = k.task_id
             WHERE k.appraiser_approved = 1 AND k.user_id IN ({ids}) GROUP BY 1, 2, 3, 4",
            &[],
            users,
        )
        .await?;
        for (user, hashtag, event, orphan, n) in rows {
            let Some(facts) = all.get_mut(&user) else { continue };
            if orphan {
                facts.orphans += n;
            } else {
                facts.logs.push((hashtag, event, n));
            }
        }
    }
    if needs.ig_karma {
        let sql = "SELECT user_id, ig_id, total_karma FROM user_ig_karma WHERE user_id IN ({ids})";
        pairs(conn, sql, users, &mut all, |f| &mut f.ig_karma).await?;
    }
    if needs.skills {
        let sql = "SELECT user_id, skill_id, completed_task_count FROM user_skill_progress WHERE user_id IN ({ids})";
        pairs(conn, sql, users, &mut all, |f| &mut f.skills).await?;
    }
    if needs.streaks {
        let sql = "SELECT user_id, streak_type, current_streak FROM user_streak WHERE user_id IN ({ids})";
        pairs(conn, sql, users, &mut all, |f| &mut f.streaks).await?;
    }
    Ok(all)
}
