//! SQL for the boards. Each query returns rows already in board order, so
//! ordering keeps MySQL's collation semantics exactly as the Django ORM did.

use chrono::NaiveDateTime;
use sqlx::MySqlPool;

use crate::peers::{StaffLink, WalletRow};

/// One student row in board order.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StudentRow {
    /// `user.id`
    pub id: String,
    /// `user.muid`
    pub muid: String,
    /// `user.full_name`
    pub full_name: String,
    /// Wallet karma (all-time) or this month's karma.
    pub total_karma: i64,
}

/// One college row in board order.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CollegeRow {
    /// `organization.id`
    pub id: String,
    /// `organization.code`
    pub code: String,
    /// `organization.title`
    pub title: String,
    /// Karma total.
    pub total_karma: i64,
    /// Member count (all-time) or active students (monthly).
    pub students: i64,
}

/// Users eligible for the student boards: active, in the Discord guild, with
/// a Student role link and a College membership (Django `eligible_students`).
const ELIGIBLE: &str = concat!(
    platform::active_user!(),
    " AND u.exist_in_guild = 1
    AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                WHERE rl.user_id = u.id AND r.title = 'Student')
    AND EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                WHERE l.user_id = u.id AND o.org_type = 'College')"
);

/// All-time student board: wallet karma, ties by most recent wallet update,
/// then oldest wallet, then user id (Django `student_board`).
pub async fn students_all_time(pool: &MySqlPool) -> sqlx::Result<Vec<StudentRow>> {
    let sql = format!(
        "SELECT u.id, u.muid, u.full_name, CAST(COALESCE(w.karma, 0) AS SIGNED) AS total_karma
         FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id
         WHERE {ELIGIBLE}
         ORDER BY w.karma DESC, w.updated_at DESC, w.created_at ASC, u.id ASC"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).fetch_all(pool).await
}

/// This month's student board: approved karma plus intern karma earned in
/// `[start, end)`, positive totals only, ties by user id.
///
/// Django summed unapproved and rejected logs too; only approved logs count
/// here, as on the monthly college board and in wallets.
pub async fn students_monthly(
    pool: &MySqlPool,
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> sqlx::Result<Vec<StudentRow>> {
    let sql = format!(
        "SELECT u.id, u.muid, u.full_name, CAST(t.total AS SIGNED) AS total_karma
         FROM (
             SELECT user_id, SUM(karma) AS total FROM (
                 SELECT user_id, karma FROM karma_activity_log
                 WHERE appraiser_approved = 1 AND created_at >= ? AND created_at < ?
                 UNION ALL
                 SELECT user_id, karma FROM intern_karma_activity_log
                 WHERE created_at >= ? AND created_at < ?
             ) m GROUP BY user_id HAVING SUM(karma) > 0
         ) t JOIN `user` u ON u.id = t.user_id
         WHERE {ELIGIBLE}
         ORDER BY t.total DESC, u.id ASC"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(start).bind(end).bind(start).bind(end).fetch_all(pool).await
}

/// All-time college board from the cached totals (Django `college_board`).
pub async fn colleges_all_time(pool: &MySqlPool) -> sqlx::Result<Vec<CollegeRow>> {
    sqlx::query_as(
        "SELECT id, code, title, CAST(cached_total_karma AS SIGNED) AS total_karma,
                CAST(cached_member_count AS SIGNED) AS students
         FROM organization WHERE org_type = 'College'
         ORDER BY cached_total_karma DESC, id ASC",
    )
    .fetch_all(pool)
    .await
}

/// This month's college board: approved and intern karma of every member,
/// each award counted once per college, and the number of members who earned
/// any (Django `monthly_college_board`, without its per-college subqueries).
pub async fn colleges_monthly(
    pool: &MySqlPool,
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> sqlx::Result<Vec<CollegeRow>> {
    sqlx::query_as(
        "SELECT o.id, o.code, o.title, CAST(SUM(a.total) AS SIGNED) AS total_karma,
                CAST(COUNT(*) AS SIGNED) AS students
         FROM (
             SELECT user_id, SUM(karma) AS total FROM (
                 SELECT user_id, karma FROM karma_activity_log
                 WHERE appraiser_approved = 1 AND created_at >= ? AND created_at < ?
                 UNION ALL
                 SELECT user_id, karma FROM intern_karma_activity_log
                 WHERE created_at >= ? AND created_at < ?
             ) m GROUP BY user_id
         ) a
         JOIN (SELECT DISTINCT org_id, user_id FROM user_organization_link) l ON l.user_id = a.user_id
         JOIN organization o ON o.id = l.org_id AND o.org_type = 'College'
         GROUP BY o.id, o.code, o.title
         ORDER BY total_karma DESC, o.id ASC",
    )
    .bind(start)
    .bind(end)
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
}

/// First college (by membership id) of every user who has one: the
/// `institution` column of the student boards.
pub async fn first_colleges(pool: &MySqlPool) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as(
        "SELECT l.user_id, o.title FROM user_organization_link l
         JOIN organization o ON o.id = l.org_id
         WHERE o.org_type = 'College'
         ORDER BY l.user_id, l.id",
    )
    .fetch_all(pool)
    .await
}

/// Every wallet, for the percentile and the peer rank groups.
pub async fn wallets(pool: &MySqlPool) -> sqlx::Result<Vec<WalletRow>> {
    sqlx::query_as("SELECT user_id, CAST(karma AS SIGNED) AS karma, updated_at, created_at FROM wallet")
        .fetch_all(pool)
        .await
}

/// Mentor and Enabler role links (verified or not) still in force: they
/// decide the peer group. A link taken back or expired no longer does.
pub async fn staff_links(pool: &MySqlPool) -> sqlx::Result<Vec<StaffLink>> {
    sqlx::query_as(concat!(
        "SELECT DISTINCT l.user_id, r.title, l.verified = 1 FROM user_role_link l
         JOIN role r ON r.id = l.role_id
         WHERE r.title IN ('Mentor', 'Enabler') AND ",
        platform::link_in_force!("l")
    ))
    .fetch_all(pool)
    .await
}

/// Users that are not suspended (the percentile denominator).
pub async fn active_users(pool: &MySqlPool) -> sqlx::Result<i64> {
    let (n,): (i64,) =
        sqlx::query_as(concat!("SELECT CAST(COUNT(*) AS SIGNED) FROM `user` u WHERE ", platform::active_user!()))
            .fetch_one(pool)
            .await?;
    Ok(n)
}
