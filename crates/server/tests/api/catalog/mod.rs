//! Wave 4 catalogue routes: skills, categories, task channels and the
//! feature settings (`crates/catalog`).
//!
//! Rows a test writes carry its mark and ids that sort after every seeded
//! id (tests elsewhere pick "the first skill by id"); each test removes
//! them, their audit rows with them. Tests that compare a whole table, or
//! change shared settings, hold that table's lock: [`channels`] (the task
//! channel dropdown test takes it too), [`settings`] (the public app
//! version test takes it too) and [`skills`] (the cached dropdown).

mod categories;
mod channels;
mod settings;
mod skills;

use axum::http::StatusCode;
use serde_json::Value;
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard};

use crate::common::{Fixture, TestApp};

static CHANNELS: Mutex<()> = Mutex::const_new(());
static SETTINGS: Mutex<()> = Mutex::const_new(());
static SKILLS: Mutex<()> = Mutex::const_new(());

/// Held while a test writes or compares the whole `channel` table.
pub async fn channel_lock() -> MutexGuard<'static, ()> {
    CHANNELS.lock().await
}

/// Held while a test changes or compares `system_setting`.
pub async fn settings_lock() -> MutexGuard<'static, ()> {
    SETTINGS.lock().await
}

/// Held by the skill tests.
async fn skill_lock() -> MutexGuard<'static, ()> {
    SKILLS.lock().await
}

/// A fresh mark: `w4c<tag><8 hex>`.
pub fn mark(tag: &str) -> String {
    format!("w4c{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// An id that sorts after every seeded one.
pub fn late_id() -> String {
    format!("zzzz{}", &uuid::Uuid::new_v4().to_string()[4..])
}

/// A deleted draft task of the test's own (no list shows it), hashtag
/// `mark`, for in-use refusals; its id.
pub async fn hidden_task(pool: &MySqlPool, by: &Fixture, mark: &str, channel: Option<&str>) -> String {
    let id = late_id();
    let kind: String =
        sqlx::query_scalar("SELECT id FROM task_type ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    sqlx::query(
        "INSERT INTO task_list (id, hashtag, title, karma, active, variable_karma, type_id, channel_id, is_deleted,
                                created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, ?, 5, 0, 0, ?, ?, 1, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(mark)
    .bind(mark)
    .bind(kind)
    .bind(channel)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Removes tasks by id, their skill links first.
pub async fn drop_tasks(pool: &MySqlPool, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    for sql in ["DELETE FROM task_skill_link WHERE task_id IN ({ids})", "DELETE FROM task_list WHERE id IN ({ids})"] {
        platform::sql::query_in(sql, &[], ids).execute(pool).await.unwrap();
    }
}

/// Removes the audit rows about these ids.
pub async fn drop_audits(pool: &MySqlPool, ids: &[String]) {
    if !ids.is_empty() {
        let sql = "DELETE FROM system_action_log WHERE entity_id IN ({ids})";
        platform::sql::query_in(sql, &[], ids).execute(pool).await.unwrap();
    }
}

/// The audit actions about `id` of `entity`, oldest first, with their
/// actor and data.
pub async fn audits(pool: &MySqlPool, entity: &str, id: &str) -> Vec<(String, String, Value, Value)> {
    crate::orgs::audits(pool, entity, id).await.into_iter().map(|(a, by, _, old, new)| (a, by, old, new)).collect()
}

/// Asserts that each `(method, path)` answers 405 in the envelope.
pub async fn assert_405(t: &TestApp, token: &str, combos: &[(&str, String)]) {
    for (method, path) in combos {
        let res = t.json(method, path, Some(token), &serde_json::json!({})).await;
        assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}: {}", res.json);
        assert_eq!(res.general(), Some(format!("Method \"{method}\" not allowed.").as_str()), "{}", res.json);
    }
}
