//! Role links for the permission tests: the role titles they grant, given
//! and taken back per user.

use sqlx::MySqlPool;

use super::Fixture;

/// Active users the seed gave none of the titles these tests grant. The
/// links a test gives are created by the user and left out here, so a test
/// that stopped before its `reset` shifts no other pick; each test resets its
/// users before granting.
pub const PLAIN: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id
                    AND rl.created_by <> rl.user_id
                    AND (r.title IN ('Admins', 'Associate', 'IG Lead') OR r.title LIKE '% IGLead'
                         OR r.title LIKE '% CampusIGLead'))";

/// The seed's system account (`tools/seed.py` `SYSTEM_ID`).
const SEED_SYSTEM: &str = "00000000-0000-4000-8000-000000000001";

/// Who a missing role with this title is created by: a fixed title belongs
/// to the seed's system account, so that dropping the test account that
/// happened to create it first cannot cascade it (and every other test's
/// links to it) away; a test's own title goes with its account.
pub fn creator_of<'a>(title: &str, user: &'a str) -> &'a str {
    if platform::permission::role::FIXED.contains(&title) { SEED_SYSTEM } else { user }
}

/// The id of the role with this exact title, created when missing.
async fn role(pool: &MySqlPool, title: &str, user: &str) -> String {
    let creator = creator_of(title, user);
    sqlx::query(
        "INSERT INTO role (id, title, updated_by, updated_at, created_by, created_at)
         SELECT UUID(), ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP() FROM DUAL
         WHERE NOT EXISTS (SELECT 1 FROM role WHERE title = ?)",
    )
    .bind(title)
    .bind(creator)
    .bind(creator)
    .bind(title)
    .execute(pool)
    .await
    .unwrap();
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id, title FROM role WHERE title = ?").bind(title).fetch_all(pool).await.unwrap();
    rows.into_iter().find(|(_, t)| t == title).unwrap_or_else(|| panic!("{title:?} collides with another title")).0
}

/// Gives `user` a role link with this title, creating the role when missing.
pub async fn grant(pool: &MySqlPool, user: &Fixture, title: &str, verified: bool, active: bool) {
    let role_id = role(pool, title, &user.id).await;
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
         VALUES (UUID(), ?, ?, ?, ?, UTC_TIMESTAMP(), ?, 0)",
    )
    .bind(&user.id)
    .bind(role_id)
    .bind(verified)
    .bind(&user.id)
    .bind(active)
    .execute(pool)
    .await
    .unwrap();
}

#[test]
fn fixed_titles_belong_to_the_seed_system_account() {
    assert_eq!(creator_of("Zonal Campus Lead", "u-1"), SEED_SYSTEM);
    assert_eq!(creator_of("WEB IGLead", "u-1"), "u-1");
}

/// Removes every role link the tests gave this user.
pub async fn reset(pool: &MySqlPool, user: &Fixture) {
    sqlx::query(
        "DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND l.created_by = l.user_id
         AND (r.title IN ('Admins', 'Associate', 'IG Lead') OR r.title LIKE '% IGLead' OR r.title LIKE '% CampusIGLead')",
    )
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}
