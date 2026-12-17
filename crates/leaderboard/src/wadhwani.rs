//! Wadhwani programme boards: approved karma on eight programme tasks by
//! students in the Discord guild, top 12 colleges and top 20 zones.
//!
//! Each award is counted once even when a student has duplicate membership
//! rows (Django's join counted it once per row), and ties end on the college
//! id or zone name (Django's tie order was undefined).

use serde::Serialize;
use sqlx::MySqlPool;

/// Programme task hashtags (Django `wadhwani_hashtags`).
pub const HASHTAGS: [&str; 8] = [
    "#lp24-interpersonalskills",
    "#lp24-professional",
    "#lp24-obtainanappropriatejob",
    "#ge-speaking-listening",
    "#ge-problemsolving",
    "#cl-entrp-customer",
    "#cl-entrp-mindset",
    "#cl-entrp-intro",
];

const AWARDS: &str = "FROM organization o
    JOIN (SELECT DISTINCT org_id, user_id FROM user_organization_link) l ON l.org_id = o.id
    JOIN `user` u ON u.id = l.user_id AND u.exist_in_guild = 1
    JOIN karma_activity_log k ON k.user_id = u.id AND k.appraiser_approved = 1
    JOIN task_list t ON t.id = k.task_id
         AND t.hashtag IN (?, ?, ?, ?, ?, ?, ?, ?)
    WHERE o.org_type = 'College'
      AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                  WHERE rl.user_id = u.id AND r.title = 'Student')";

/// A college row.
#[derive(Debug, Serialize, sqlx::FromRow, PartialEq, Eq)]
pub struct CollegeRow {
    /// College code.
    pub code: String,
    /// College name.
    pub title: String,
    /// Programme karma.
    pub total_karma: i64,
    /// Students with programme karma.
    pub students: i64,
}

/// A zone row.
#[derive(Debug, Serialize, sqlx::FromRow, PartialEq, Eq)]
pub struct ZoneRow {
    /// Zone name (null for colleges without a district).
    pub zone_name: Option<String>,
    /// Programme karma.
    pub total_karma: i64,
    /// Students with programme karma.
    pub students: i64,
}

fn bind_tags<O>(
    mut q: sqlx::query::QueryAs<'_, sqlx::MySql, O, sqlx::mysql::MySqlArguments>,
) -> sqlx::query::QueryAs<'_, sqlx::MySql, O, sqlx::mysql::MySqlArguments> {
    for tag in HASHTAGS {
        q = q.bind(tag);
    }
    q
}

/// Top 12 colleges.
pub async fn colleges(pool: &MySqlPool) -> sqlx::Result<Vec<CollegeRow>> {
    let sql = format!(
        "SELECT o.code, o.title, CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) AS total_karma,
                CAST(COUNT(DISTINCT u.id) AS SIGNED) AS students
         {AWARDS}
         GROUP BY o.id, o.code, o.title
         ORDER BY total_karma DESC, o.id ASC LIMIT 12"
    );
    bind_tags(sqlx::query_as(sqlx::AssertSqlSafe(sql))).fetch_all(pool).await
}

/// Top 20 zones (grouped by zone name, as Django did).
pub async fn zones(pool: &MySqlPool) -> sqlx::Result<Vec<ZoneRow>> {
    let awards = AWARDS.replacen(
        "WHERE o.org_type",
        "LEFT JOIN district d ON d.id = o.district_id LEFT JOIN zone z ON z.id = d.zone_id
    WHERE o.org_type",
        1,
    );
    let sql = format!(
        "SELECT z.name AS zone_name, CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) AS total_karma,
                CAST(COUNT(DISTINCT u.id) AS SIGNED) AS students
         {awards}
         GROUP BY z.name
         ORDER BY total_karma DESC, zone_name ASC LIMIT 20"
    );
    bind_tags(sqlx::query_as(sqlx::AssertSqlSafe(sql))).fetch_all(pool).await
}
