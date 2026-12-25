//! Interest-group pages (`dashboard/ig/*`): the admin list, one group's
//! page, the active list, joining or leaving as a learner, requests and a
//! group's status.
//!
//! Callers come from [`LONE`]: their links never change another test's
//! pick. There are only a few, so the group tests share them: each holds
//! [`serial`] and removes what it gave. Groups a test creates are named with its mark, sort last by id, and
//! are active only inside [`serial`], which the tests that compare the
//! public group lists also take.

mod edits;
mod export;
mod members;
mod people_locks;
mod projects;
mod read;
mod requests;
mod writes;

use serde_json::Value;
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard};

/// The group routes' prefix (under `/api/v1/`).
pub const IG: &str = "dashboard/ig";

/// Active users with a private profile and no seeded role, organisation or
/// interest-group link (on `user u`). Links a test gives are created by the
/// user and left out, so a grant or a join shifts no pick. The user other
/// modules' tests take as `common::someone` (the first active user without
/// the seed's Admins link) is left out too: a lead role given here would
/// let them past those tests' role checks while both run.
pub const LONE: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND u.id <> (SELECT f.id FROM `user` f WHERE f.suspended_at IS NULL AND f.suspended_by IS NULL
        AND NOT EXISTS (SELECT 1 FROM user_role_link fl JOIN role fr ON fr.id = fl.role_id WHERE fl.user_id = f.id
            AND fr.title = 'Admins' AND fl.verified = 1 AND fl.is_active = 1 AND fl.created_by <> fl.user_id)
        ORDER BY f.id LIMIT 1)
    AND NOT EXISTS (SELECT 1 FROM user_role_link rl WHERE rl.user_id = u.id AND rl.created_by <> rl.user_id)
    AND NOT EXISTS (SELECT 1 FROM user_organization_link o WHERE o.user_id = u.id)
    AND NOT EXISTS (SELECT 1 FROM user_ig_link l WHERE l.user_id = u.id AND l.created_by <> l.user_id)
    AND NOT EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.is_public = 1)";

/// Held for a whole group test: they bump one list version and share groups.
static GROUPS: Mutex<()> = Mutex::const_new(());

/// Takes the group tests' lock.
pub async fn serial() -> MutexGuard<'static, ()> {
    GROUPS.lock().await
}

/// Inserts a group and returns its id, which sorts after every seeded id
/// (tests that take the first group by id never get it).
pub async fn insert_ig(pool: &MySqlPool, name: &str, code: &str, status: &str, by: &str, leads: &Value) -> String {
    let id = format!("ffffffff{}", &uuid::Uuid::new_v4().to_string()[8..]);
    sqlx::query(
        "INSERT INTO interest_group (id, name, code, category, status, leads, about, updated_by, updated_at,
                                     created_by, created_at)
         VALUES (?, ?, ?, 'maker', ?, ?, 'W2 test group', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(name)
    .bind(code)
    .bind(status)
    .bind(leads.to_string())
    .bind(by)
    .bind(by)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Removes the groups whose name starts with `mark`, with their links.
pub async fn drop_igs(pool: &MySqlPool, mark: &str) {
    for sql in [
        "DELETE l FROM user_ig_lvl_link l JOIN interest_group g ON g.id = l.ig_id WHERE g.name LIKE CONCAT(?, '%')",
        "DELETE l FROM user_ig_link l JOIN interest_group g ON g.id = l.ig_id WHERE g.name LIKE CONCAT(?, '%')",
        "DELETE FROM interest_group WHERE name LIKE CONCAT(?, '%')",
    ] {
        sqlx::query(sql).bind(mark).execute(pool).await.unwrap();
    }
}
