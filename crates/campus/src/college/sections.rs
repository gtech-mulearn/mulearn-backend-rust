//! The member sections of a college's public page ([`super::public`]), one query each over its members
//! ([`Scope::members`]): the top ten wallets, the active IG chapters with their learners, and karma by IG
//! category (`CampusDetailsPublicSerializer`, `get_karma_by_cluster` in `serializers.py`).
//!
//! Django's sections counted every user with a verified link, suspended accounts included; chapters and
//! clusters already counted each member once (W3-ZD-4 applied here as on every campus page).

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use sqlx::{FromRow, MySqlPool};

use crate::scope::{MEMBER_LINKS, Scope};

/// The most members on the page's leaderboard.
pub const TOP: i64 = 10;

/// A member with a wallet.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Learner {
    /// The member.
    pub user_id: String,
    /// Their name.
    pub full_name: String,
    /// Their μID.
    pub muid: String,
    /// Wallet karma.
    pub karma: i64,
}

/// The top query, with `{}` for the member filter; the limit is bound last.
pub const TOP_SQL: &str = "SELECT u.id AS user_id, u.full_name, u.muid, w.karma FROM `user` u \
     JOIN wallet w ON w.user_id = u.id WHERE {} ORDER BY w.karma DESC, w.created_at, u.id LIMIT ?";

/// The [`TOP`] members of `college` by karma, ties by the older wallet, then by id (Django had no tiebreak
/// after the wallet's age).
///
/// # Errors
/// A failed query.
pub async fn top(pool: &MySqlPool, college: &str) -> sqlx::Result<Vec<Learner>> {
    let members = Scope::College(college.to_owned()).members();
    let sql = TOP_SQL.replacen("{}", &members.sql(), 1);
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), members.args().iter().cloned())
        .bind(TOP)
        .fetch_all(pool)
        .await
}

/// An active IG chapter of the college, with its lead and its learners among the members.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Chapter {
    /// `campus_ig_chapter.id`.
    pub id: String,
    /// The group's name.
    pub ig_name: String,
    /// The group's code.
    pub ig_code: String,
    /// The chapter's lead.
    pub lead_id: Option<String>,
    /// Their name.
    pub lead_name: Option<String>,
    /// Their μID.
    pub lead_muid: Option<String>,
    /// Members learning in the group now, each once.
    pub learners: i64,
}

impl Chapter {
    /// The chapter in Django's keys.
    ///
    /// ```
    /// use campus::college::sections::Chapter;
    /// let c = Chapter { id: "ch".into(), ig_name: "Web".into(), ig_code: "WEB".into(), lead_id: None, lead_name: None, lead_muid: None, learners: 2 };
    /// assert_eq!(c.json().to_string(), r#"{"ig_chapter_id":"ch","ig_name":"Web","ig_code":"WEB","lead":null,"member_count":2}"#);
    /// let led = Chapter { lead_id: Some("u".into()), lead_name: Some("Asha".into()), lead_muid: Some("a@mulearn".into()), ..c };
    /// assert_eq!(led.json()["lead"].to_string(), r#"{"user_id":"u","full_name":"Asha","muid":"a@mulearn"}"#);
    /// ```
    pub fn json(&self) -> Value {
        let lead = self
            .lead_id
            .as_ref()
            .map(|id| json!({ "user_id": id, "full_name": self.lead_name, "muid": self.lead_muid }));
        json!({
            "ig_chapter_id": self.id,
            "ig_name": self.ig_name,
            "ig_code": self.ig_code,
            "lead": lead,
            "member_count": self.learners,
        })
    }
}

/// The chapter query, with `{}` for the member filter; the college is bound after the filter's values.
pub const CHAPTERS: &str = "SELECT c.id, ig.name AS ig_name, ig.code AS ig_code, lu.id AS lead_id, \
     lu.full_name AS lead_name, lu.muid AS lead_muid, \
     (SELECT COUNT(DISTINCT l.user_id) FROM user_ig_link l JOIN `user` u ON u.id = l.user_id \
      WHERE l.ig_id = c.ig_id AND l.is_active = 1 AND l.assignment_type = 'LEARNER' AND {}) AS learners \
     FROM campus_ig_chapter c JOIN interest_group ig ON ig.id = c.ig_id LEFT JOIN `user` lu ON lu.id = c.lead_id \
     WHERE c.org_id = ? AND c.is_active = 1 ORDER BY c.created_at, c.id";

/// The active chapters of `college`, oldest first.
///
/// # Errors
/// A failed query.
pub async fn chapters(pool: &MySqlPool, college: &str) -> sqlx::Result<Vec<Value>> {
    let members = Scope::College(college.to_owned()).members();
    let sql = CHAPTERS.replacen("{}", &members.sql(), 1);
    let rows: Vec<Chapter> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), members.args().iter().cloned())
            .bind(college)
            .fetch_all(pool)
            .await?;
    Ok(rows.iter().map(Chapter::json).collect())
}

/// The cluster query, with the member links filter (`{links}`) and the member filter (`{members}`): each
/// member under the category of their first active LEARNER link (by join time, then link id).
pub const CLUSTERS: &str = "SELECT pc.category, CAST(COALESCE(SUM(w.karma), 0) AS SIGNED) AS karma, \
     CAST(COUNT(*) AS SIGNED) AS members FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id LEFT JOIN \
     (SELECT l.user_id, ig.category, ROW_NUMBER() OVER (PARTITION BY l.user_id ORDER BY l.created_at, l.id) AS rn \
      FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id WHERE l.is_active = 1 \
      AND l.assignment_type = 'LEARNER' AND l.user_id IN (SELECT u.id FROM {from} WHERE {links})) pc \
     ON pc.user_id = u.id AND pc.rn = 1 WHERE {members} GROUP BY pc.category";

/// `{category: {total_karma, member_count}}` from `(category, karma, members)` rows: a missing or empty
/// category is `unclustered` (the two summed), keys in name order.
///
/// ```
/// use campus::college::sections::clusters_body;
/// let rows = vec![(Some("coder".into()), 40, 2), (None, 5, 1), (Some(String::new()), 1, 1)];
/// assert_eq!(
///     clusters_body(rows).to_string(),
///     r#"{"coder":{"total_karma":40,"member_count":2},"unclustered":{"total_karma":6,"member_count":2}}"#
/// );
/// ```
pub fn clusters_body(rows: Vec<(Option<String>, i64, i64)>) -> Value {
    let mut groups: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    for (category, karma, count) in rows {
        let key = category.filter(|c| !c.is_empty()).unwrap_or_else(|| "unclustered".into());
        let slot = groups.entry(key).or_default();
        *slot = (slot.0 + karma, slot.1 + count);
    }
    let out: Map<String, Value> = groups
        .into_iter()
        .map(|(k, (karma, count))| (k, json!({ "total_karma": karma, "member_count": count })))
        .collect();
    Value::Object(out)
}

/// Karma by IG category of `college`'s members.
///
/// # Errors
/// A failed query.
pub async fn clusters(pool: &MySqlPool, college: &str) -> sqlx::Result<Value> {
    let scope = Scope::College(college.to_owned());
    let (links, members) = (scope.member_links(), scope.members());
    let sql =
        CLUSTERS.replace("{from}", MEMBER_LINKS).replace("{links}", &links.sql()).replace("{members}", &members.sql());
    let args = links.args().iter().chain(members.args()).cloned();
    let rows: Vec<(Option<String>, i64, i64)> =
        platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args).fetch_all(pool).await?;
    Ok(clusters_body(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_query_has_one_member_hole() {
        for q in [TOP_SQL, CHAPTERS] {
            assert_eq!(q.matches("{}").count(), 1, "{q}");
        }
        assert_eq!(TOP_SQL.matches('?').count(), 1);
        assert!(TOP_SQL.contains("ORDER BY w.karma DESC, w.created_at, u.id"));
        assert!(CHAPTERS.contains("l.is_active = 1 AND l.assignment_type = 'LEARNER'"));
        assert!(CLUSTERS.contains("ORDER BY l.created_at, l.id) AS rn") && CLUSTERS.contains("pc.rn = 1"));
        assert_eq!(clusters_body(vec![]), json!({}));
    }
}
