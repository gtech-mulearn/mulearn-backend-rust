//! Fixtures of part 2: public learners with karma, interest groups,
//! colleges and their members, company tasks and karma logs.

use sqlx::MySqlPool;

use crate::common::Fixture;

/// Makes `user` a public learner holding `karma`.
pub async fn public(pool: &MySqlPool, user: &Fixture, karma: i64) {
    sqlx::query(
        "INSERT INTO user_settings (id, user_id, is_public, updated_by, updated_at, created_by, created_at,
                                    is_userterms_approved, active_persona)
         VALUES (UUID(), ?, 1, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP(), 1, 'learner')",
    )
    .bind(&user.id)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO wallet (id, user_id, karma, coin, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), ?, ?, 0, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(karma)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// A fresh active interest group named `name`; its id.
pub async fn ig(pool: &MySqlPool, by: &Fixture, name: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO interest_group (id, name, code, category, updated_by, updated_at, created_by, created_at, status)
         VALUES (?, ?, ?, 'others', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP(), 'active')",
    )
    .bind(&id)
    .bind(name)
    .bind(&uuid::Uuid::new_v4().simple().to_string()[..10])
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Removes interest group `id` and what the tests linked to it.
pub async fn drop_ig(pool: &MySqlPool, id: &str) {
    for sql in [
        "DELETE FROM mentorship_session WHERE entity_id = ?",
        "DELETE k FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id WHERE t.ig_id = ?",
        "DELETE FROM task_list WHERE ig_id = ?",
        "DELETE FROM user_ig_link WHERE ig_id = ?",
        "DELETE FROM interest_group WHERE id = ?",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id).execute(pool).await.unwrap();
    }
}

/// Makes `user` a learner of interest group `ig`.
pub async fn learner(pool: &MySqlPool, user: &Fixture, ig: &str) {
    sqlx::query(
        "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active)
         VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), 'LEARNER', 1)",
    )
    .bind(&user.id)
    .bind(ig)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// A fresh College organisation titled `title`; its id.
pub async fn college(pool: &MySqlPool, by: &Fixture, title: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO organization (id, title, code, org_type, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, ?, 'College', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(title)
    .bind(&uuid::Uuid::new_v4().simple().to_string()[..12])
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Removes organisation `id` and its member links.
pub async fn drop_org(pool: &MySqlPool, id: &str) {
    sqlx::query("DELETE FROM user_organization_link WHERE org_id = ?").bind(id).execute(pool).await.unwrap();
    sqlx::query("DELETE FROM organization WHERE id = ?").bind(id).execute(pool).await.unwrap();
}

/// Makes `user` a verified member of `org`.
pub async fn member(pool: &MySqlPool, user: &Fixture, org: &str, graduation: Option<&str>) {
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, graduation_year, verified, created_by, created_at)
         VALUES (UUID(), ?, ?, ?, 1, ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(org)
    .bind(graduation)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// The id of the seed's task type titled `General`.
pub async fn general(pool: &MySqlPool) -> String {
    sqlx::query_scalar("SELECT id FROM task_type WHERE title = 'General' LIMIT 1").fetch_one(pool).await.unwrap()
}

/// A task of `company` by `by` in `status`, worth 10 karma; its id.
pub async fn task(pool: &MySqlPool, company: &str, by: &Fixture, status: &str, ig: Option<&str>) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO task_list (id, hashtag, title, karma, type_id, ig_id, active, approval_status,
                                submitted_by_company_id, requested_by, updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, 'Company task', 10, ?, ?, ? = 'approved', ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(format!("#w4c{}", &id[..8]))
    .bind(general(pool).await)
    .bind(ig)
    .bind(status)
    .bind(status)
    .bind(company)
    .bind(&by.id)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A karma log of `user` on `task`, approved or not.
pub async fn log(pool: &MySqlPool, task: &str, user: &Fixture, karma: i64, approved: bool) {
    sqlx::query(
        "INSERT INTO karma_activity_log (id, user_id, karma, task_id, appraiser_approved, peer_approved, updated_by,
                                         updated_at, created_by, created_at)
         VALUES (UUID(), ?, ?, ?, ?, 1, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(karma)
    .bind(task)
    .bind(approved)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// The descriptions of the legacy notes titled `title` that `user` received.
pub async fn told(pool: &MySqlPool, user: &str, title: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT description FROM notification WHERE user_id = ? AND title = ? ORDER BY description")
        .bind(user)
        .bind(title)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// An `IG_SESSION` of `ig` by `by`, starting `days` from now, deleted or not.
pub async fn session(pool: &MySqlPool, ig: &str, by: &Fixture, days: i64, deleted: bool) {
    sqlx::query(
        "INSERT INTO mentorship_session (id, title, starts_at, ends_at, status, session_type, entity_id, is_deleted,
                                         created_by, created_at, updated_by, updated_at)
         VALUES (UUID(), 'Group call', UTC_TIMESTAMP() + INTERVAL ? DAY,
                 UTC_TIMESTAMP() + INTERVAL ? DAY + INTERVAL 1 HOUR, 'SCHEDULED',
                 'IG_SESSION', ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(days)
    .bind(days)
    .bind(ig)
    .bind(deleted)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
}
