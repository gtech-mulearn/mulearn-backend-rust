//! The task pages (`dashboard/task/*`): task types, the reference lists,
//! staff task administration, the review queue and the public list.
//!
//! The seed's Admin is the staff caller; users with no staff role come from
//! [`crate::common::someone`]-style picks. Rows a test writes carry that
//! test's mark (a title or hashtag prefix), and each test first removes what
//! a failed run of it left.

mod ig;
mod karma;
mod one_connection;
mod public;
mod review;
mod staff;
mod types;

use serde_json::Value;
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard};

use crate::common::{Fixture, TestApp, admin, pick, token};

/// The task routes' prefix (under `/api/v1/`).
pub const T: &str = "dashboard/task";

/// Active users the seed gave no Admins, Fellow or Associate link (on `user u`).
/// Links a test gives are created by the user and left out, so a grant shifts
/// no other test's pick.
pub const UNSTAFFED: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id
                    AND rl.created_by <> rl.user_id AND r.title IN ('Admins', 'Fellow', 'Associate'))";

/// Held for a whole task test: their cleanups delete overlapping ranges of
/// `task_list` and its history rows, which deadlock when run at once.
static TASKS: Mutex<()> = Mutex::const_new(());

/// A test's callers: the Admin and a user with no staff role.
pub struct Staff {
    _serial: MutexGuard<'static, ()>,
    pub t: TestApp,
    pub admin: Fixture,
    pub admin_token: String,
    pub plain: Fixture,
    pub plain_token: String,
}

impl Staff {
    /// The app, the Admin and the `offset`-th unstaffed user.
    pub async fn start(offset: u32) -> Option<Self> {
        Self::start_with(offset, &[]).await
    }

    /// [`Self::start`] with these settings overridden.
    pub async fn start_with(offset: u32, overrides: &[(&str, &str)]) -> Option<Self> {
        let serial = TASKS.lock().await;
        let t = crate::common::Pending::new(overrides).await?.start().await;
        let admin = admin(&t.pool).await;
        let plain = pick(&t.pool, UNSTAFFED, offset).await;
        Some(Self { _serial: serial, admin_token: token(&admin), plain_token: token(&plain), admin, plain, t })
    }
}

/// Removes the task types titled with `mark` and the tasks whose hashtag
/// starts with it.
pub async fn cleanup(pool: &MySqlPool, mark: &str) {
    for sql in [
        "DELETE s FROM task_skill_link s JOIN task_list t ON t.id = s.task_id WHERE t.hashtag LIKE CONCAT(?, '%')",
        "DELETE FROM system_action_log WHERE entity_name = 'task_list' AND entity_id IN
         (SELECT id FROM task_list WHERE hashtag LIKE CONCAT(?, '%'))",
        "DELETE FROM task_list WHERE hashtag LIKE CONCAT(?, '%')",
        "DELETE FROM task_type WHERE title LIKE CONCAT(?, '%')",
    ] {
        sqlx::query(sql).bind(mark).execute(pool).await.unwrap();
    }
}

/// The single value `sql` selects.
pub async fn first(pool: &MySqlPool, sql: &str) -> String {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).fetch_one(pool).await.unwrap()
}

/// The id of the task with this hashtag.
pub async fn task_id(pool: &MySqlPool, hashtag: &str) -> String {
    sqlx::query_scalar("SELECT id FROM task_list WHERE hashtag = ?").bind(hashtag).fetch_one(pool).await.unwrap()
}

/// The task's history: each action and its `new_data`, by action (rows of
/// one second have no order).
pub async fn history(pool: &MySqlPool, id: &str) -> std::collections::BTreeMap<String, Value> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT action_type, CAST(new_data AS CHAR) FROM system_action_log
         WHERE entity_name = 'task_list' AND entity_id = ?",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter().map(|(a, d)| (a, d.map_or(Value::Null, |d| serde_json::from_str(&d).unwrap()))).collect()
}

/// Inserts a task with this hashtag, requested by `requester`, and returns its id.
pub async fn insert_task(pool: &MySqlPool, hashtag: &str, by: &str, requester: &str, status: &str) -> String {
    let ty = first(pool, "SELECT id FROM task_type WHERE title NOT LIKE '#w2%' ORDER BY id LIMIT 1").await;
    let ig = first(pool, "SELECT id FROM interest_group WHERE status = 'active' ORDER BY id LIMIT 1").await;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO task_list (id, hashtag, title, type_id, ig_id, active, approval_status, requested_by,
                                updated_by, updated_at, created_by, created_at)
         VALUES (?, ?, 'W2 submitted', ?, ?, 0, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(hashtag)
    .bind(ty)
    .bind(ig)
    .bind(status)
    .bind(requester)
    .bind(by)
    .bind(by)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Marks a task as an IG lead's submission (its history says so).
pub async fn mark_ig_lead(pool: &MySqlPool, id: &str, actor: &str) {
    sqlx::query(
        "INSERT INTO system_action_log (id, action_type, actor_user_id, entity_name, entity_id, new_data, created_at)
         VALUES (UUID(), 'TASK_CREATE', ?, 'task_list', ?, JSON_OBJECT('submission_source', 'ig_lead'), UTC_TIMESTAMP())",
    )
    .bind(actor)
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
}
