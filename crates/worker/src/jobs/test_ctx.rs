//! Test support for the wave 5c lane Y jobs: a [`Ctx`] on the test
//! services with settings of the test's own (a fake's address), and rows
//! the jobs read.

use std::sync::Arc;

use platform::Core;
use platform::config::Settings;

use crate::registry::Ctx;
use crate::testing::Env;

/// A run's context on `env`, its settings changed by `change`, as attempt
/// `retries + 1`.
pub fn ctx(env: &Env, retries: u32, change: impl FnOnce(&mut Settings)) -> Ctx {
    let mut settings = (*env.core.settings).clone();
    change(&mut settings);
    let core = Core { settings: Arc::new(settings), ..env.core.clone() };
    Ctx { core, task_id: format!("{}-task", env.prefix), retries, queue: env.queue("w1") }
}

/// The id of some account in the test database, for `created_by` columns.
pub async fn some_user(env: &Env) -> String {
    sqlx::query_scalar("SELECT id FROM `user` ORDER BY created_at, id LIMIT 1")
        .fetch_one(&env.core.pool)
        .await
        .expect("mu_test has accounts")
}

/// A fresh account (Discord unlinked) and its id; [`drop_user`] removes it.
pub async fn new_user(env: &Env, tag: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let muid = format!("{tag}-{}@mulearn", &id[..8]);
    sqlx::query(
        "INSERT INTO `user` (id, muid, full_name, email, admin, exist_in_guild, created_at, interested_in_work, \
         interested_in_gig_work) VALUES (?, ?, ?, ?, 0, 0, UTC_TIMESTAMP(), 0, 0)",
    )
    .bind(&id)
    .bind(&muid)
    .bind(format!("Lane {tag}"))
    .bind(format!("{tag}-{}@mulearn.test", &id[..8]))
    .execute(&env.core.pool)
    .await
    .unwrap();
    id
}

/// Deletes account `id`.
pub async fn drop_user(env: &Env, id: &str) {
    sqlx::query("DELETE FROM `user` WHERE id = ?").bind(id).execute(&env.core.pool).await.unwrap();
}
