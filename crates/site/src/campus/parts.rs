//! The sections of the public campus page, one query each. `MEMBERS` is the
//! college's verified members, as every Django section used it.

use std::collections::BTreeMap;

use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

/// The users with a verified link to the college (`?` is its id).
const MEMBERS: &str = "SELECT user_id FROM user_organization_link WHERE org_id = ? AND verified = 1";

/// The college row, with its zone and rank.
#[derive(sqlx::FromRow)]
#[allow(missing_docs)]
pub struct College {
    pub id: String,
    pub title: String,
    pub code: String,
    pub cached_member_count: i64,
    /// Set when the college has a district with a zone.
    pub zone_id: Option<String>,
    pub zone_name: Option<String>,
    /// Colleges ranked ahead by the cached karma totals.
    pub ahead: i64,
}

/// The College organisation with this code. The rank is
/// `get_college_karma_rank`'s: the cached totals, refreshed every 15 minutes
/// by Django's scheduler; older colleges rank first on a tie.
///
/// # Errors
/// A failed query.
pub async fn college(pool: &MySqlPool, code: &str) -> sqlx::Result<Option<College>> {
    sqlx::query_as(
        "SELECT o.id, o.title, o.code, o.cached_member_count, z.id AS zone_id, z.name AS zone_name,
                (SELECT COUNT(*) FROM organization a WHERE a.org_type = 'College' AND a.cached_member_count > 0
                   AND (a.cached_total_karma > o.cached_total_karma
                        OR (a.cached_total_karma = o.cached_total_karma AND a.created_at < o.created_at))) AS ahead
         FROM organization o LEFT JOIN district d ON d.id = o.district_id LEFT JOIN zone z ON z.id = d.zone_id
         WHERE o.code = ? AND o.org_type = 'College' ORDER BY o.id LIMIT 1",
    )
    .bind(code)
    .fetch_optional(pool)
    .await
}

/// `(total_members, total_karma, active_members)`: members, their wallets'
/// karma, and members whose karma changed since `since`.
pub async fn totals(pool: &MySqlPool, org: &str, since: NaiveDateTime) -> sqlx::Result<(i64, i64, i64)> {
    let sql = format!(
        "SELECT COUNT(*), CAST(COALESCE(SUM(w.karma), 0) AS SIGNED),
                CAST(COALESCE(SUM(w.karma_last_updated_at >= ?), 0) AS SIGNED)
         FROM (SELECT DISTINCT user_id FROM ({MEMBERS}) x) m LEFT JOIN wallet w ON w.user_id = m.user_id"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(since).bind(org).fetch_one(pool).await
}

/// `[{id, platform, url}]`, oldest first.
pub async fn social_links(pool: &MySqlPool, org: &str) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT id, platform, url FROM campus_social_link WHERE org_id = ? ORDER BY created_at, id")
            .bind(org)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(id, platform, url)| json!({ "id": id, "platform": platform, "url": url })).collect())
}

/// A member's Campus Lead or execom role link.
#[derive(sqlx::FromRow)]
pub struct RoleRow {
    /// The role link's id.
    pub id: String,
    /// The member.
    pub user_id: String,
    /// The member's name.
    pub full_name: String,
    /// The member's μID.
    pub muid: String,
    /// The role's title as stored.
    pub title: String,
    /// The title matches `Campus Lead` (as the column's collation compares).
    pub is_lead: i64,
    /// The role is an execom role.
    pub is_execom: i64,
}

/// Campus Lead and execom role links of members, by link id. Revoked links
/// (`is_active = 0`) are left out (W1-B45).
pub async fn roles(pool: &MySqlPool, org: &str) -> sqlx::Result<Vec<RoleRow>> {
    let sql = format!(
        "SELECT l.id, l.user_id, u.full_name, u.muid, r.title, r.title = 'Campus Lead' AS is_lead,
                r.is_execom_role AS is_execom
         FROM user_role_link l JOIN role r ON r.id = l.role_id JOIN `user` u ON u.id = l.user_id
         WHERE l.user_id IN ({MEMBERS}) AND l.is_active = 1 AND (r.title = 'Campus Lead' OR r.is_execom_role = 1)
         ORDER BY l.id"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(org).fetch_all(pool).await
}

/// The IG an execom title names: `"{ig} CampusIGLead"` or `"{ig} CampusIGCoLead"`.
///
/// ```
/// use site::campus::parts::execom_ig;
/// assert_eq!(execom_ig("WEB CampusIGLead"), Some("WEB"));
/// assert_eq!(execom_ig("AI CampusIGCoLead"), Some("AI"));
/// assert_eq!(execom_ig("CampusIGLead"), None);
/// assert_eq!(execom_ig("Treasurer"), None);
/// ```
pub fn execom_ig(title: &str) -> Option<&str> {
    ["CampusIGLead", "CampusIGCoLead"]
        .into_iter()
        .find_map(|suffix| title.strip_suffix(suffix))
        .map(str::trim)
        .filter(|ig| !ig.is_empty())
}

/// A member with a wallet.
#[derive(sqlx::FromRow)]
pub struct Learner {
    /// The member.
    pub user_id: String,
    /// The member's name.
    pub full_name: String,
    /// The member's μID.
    pub muid: String,
    /// Wallet karma.
    pub karma: i64,
}

/// The 20 members with the most karma; ties by the older wallet, then the
/// user id (W1-B17). The first 10 are the campus leaderboard.
pub async fn top_learners(pool: &MySqlPool, org: &str) -> sqlx::Result<Vec<Learner>> {
    let sql = format!(
        "SELECT w.user_id, u.full_name, u.muid, w.karma FROM wallet w JOIN `user` u ON u.id = w.user_id
         WHERE w.user_id IN ({MEMBERS}) ORDER BY w.karma DESC, w.created_at, w.user_id LIMIT 20"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(org).fetch_all(pool).await
}

type ChapterRow = (String, String, String, Option<String>, Option<String>, Option<String>, i64);

/// Active IG chapters, oldest first: `[{ig_chapter_id, ig_name, ig_code, lead, member_count}]`.
/// `member_count` is the members learning in that group now.
pub async fn chapters(pool: &MySqlPool, org: &str) -> sqlx::Result<Vec<Value>> {
    let sql = format!(
        "SELECT c.id, ig.name, ig.code, lu.id, lu.full_name, lu.muid,
                (SELECT COUNT(DISTINCT l.user_id) FROM user_ig_link l
                 WHERE l.ig_id = c.ig_id AND l.is_active = 1 AND l.assignment_type = 'LEARNER'
                   AND l.user_id IN ({MEMBERS})) AS members
         FROM campus_ig_chapter c JOIN interest_group ig ON ig.id = c.ig_id LEFT JOIN `user` lu ON lu.id = c.lead_id
         WHERE c.org_id = ? AND c.is_active = 1 ORDER BY c.created_at, c.id"
    );
    let rows: Vec<ChapterRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(org).bind(org).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, code, lead, lead_name, lead_muid, members)| {
            let lead = lead.map(|user_id| json!({ "user_id": user_id, "full_name": lead_name, "muid": lead_muid }));
            json!({ "ig_chapter_id": id, "ig_name": name, "ig_code": code, "lead": lead, "member_count": members })
        })
        .collect())
}

/// `{category: {total_karma, member_count}}` of active members, each under
/// the category of the first group they joined as a learner (by join time,
/// then link id), or `unclustered`. Keys in name order.
pub async fn karma_by_cluster(pool: &MySqlPool, org: &str) -> sqlx::Result<Value> {
    let sql = format!(
        "SELECT pc.category, CAST(COALESCE(SUM(w.karma), 0) AS SIGNED), COUNT(*)
         FROM `user` u
         LEFT JOIN wallet w ON w.user_id = u.id
         LEFT JOIN (
             SELECT l.user_id, ig.category,
                    ROW_NUMBER() OVER (PARTITION BY l.user_id ORDER BY l.created_at, l.id) AS rn
             FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
             WHERE l.is_active = 1 AND l.assignment_type = 'LEARNER' AND l.user_id IN ({MEMBERS})
         ) pc ON pc.user_id = u.id AND pc.rn = 1
         WHERE u.id IN ({MEMBERS}) AND u.suspended_at IS NULL AND u.suspended_by IS NULL
         GROUP BY pc.category"
    );
    let rows: Vec<(Option<String>, i64, i64)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(org).bind(org).fetch_all(pool).await?;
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
    Ok(Value::Object(out))
}

/// `[{ig_name, ig_code, members, total_karma}]`: each group's current
/// members (W1-B42) and their karma, each member counted once; most members
/// first, then by name.
pub async fn ig_details(pool: &MySqlPool, org: &str) -> sqlx::Result<Vec<Value>> {
    let sql = format!(
        "SELECT ig.name, ig.code, COUNT(*) AS members, CAST(SUM(w.karma) AS SIGNED)
         FROM (SELECT DISTINCT l.ig_id, l.user_id FROM user_ig_link l
               WHERE l.is_active = 1 AND l.user_id IN ({MEMBERS})) m
         JOIN interest_group ig ON ig.id = m.ig_id LEFT JOIN wallet w ON w.user_id = m.user_id
         GROUP BY ig.id, ig.name, ig.code ORDER BY members DESC, ig.name, ig.id"
    );
    let rows: Vec<(String, String, i64, Option<i64>)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(org).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|(name, code, members, karma)| {
            json!({ "ig_name": name, "ig_code": code, "members": members, "total_karma": karma })
        })
        .collect())
}

/// `[{title, ig_code, ig_name, members}]`, one row per learning circle of the
/// college with its accepted members; most members first, then by title.
pub async fn circles(pool: &MySqlPool, org: &str) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<(String, Option<String>, Option<String>, i64)> = sqlx::query_as(
        "SELECT lc.title, ig.code, ig.name,
                (SELECT COUNT(*) FROM user_circle_link u WHERE u.circle_id = lc.id AND u.accepted = 1) AS members
         FROM learning_circle lc LEFT JOIN interest_group ig ON ig.id = lc.ig_id
         WHERE lc.org_id = ? ORDER BY members DESC, lc.title, lc.id",
    )
    .bind(org)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(title, code, name, members)| json!({ "title": title, "ig_code": code, "ig_name": name, "members": members }))
        .collect())
}
