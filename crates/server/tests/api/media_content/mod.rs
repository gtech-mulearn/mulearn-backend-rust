//! Wave 4 media content (`crates/media_content`).
//!
//! Every test makes its own accounts ([`Crew`]), interest groups and
//! records, marked with a fresh [`mark`], and removes them at the end: the
//! records, their notifications, broadcasts and audit rows first, then the
//! accounts (their groups, roles and role links go with them).

mod access;
mod announce;
mod bulk;
mod posters;
mod reads;
mod writes;

use axum::body::Body;
use axum::http::header;
use serde_json::Value;
use sqlx::MySqlPool;
use tokio::sync::{MutexGuard, OnceCell, RwLockReadGuard};

use crate::common::{
    Fixture, Pending, Res, TestApp, adding_accounts, drop_account, drop_broadcasts, grant, request, throwaway, token,
};

/// The routes' prefix under `/api/v1/`.
pub const MC: &str = "dashboard/media-content";

/// The poster worker task.
pub const POSTER_TASK: &str = "mu_celery.media_content_tasks.fetch_and_attach_poster";

/// A fresh mark: `w4m<8 hex>`.
pub fn mark() -> String {
    format!("w4m{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// A test's app and throwaway accounts.
pub struct Crew {
    pub t: TestApp,
    pub users: Vec<Fixture>,
    tokens: Vec<String>,
    _accounts: RwLockReadGuard<'static, ()>,
    /// The group tests' lock, held from the first [`Crew::ig`] on: they
    /// compare the list of active groups with the table.
    groups_lock: OnceCell<MutexGuard<'static, ()>>,
}

impl Crew {
    /// The app (with `overrides`) and one account per entry of `roles`,
    /// given those verified role titles.
    pub async fn start(overrides: &[(&str, &str)], roles: &[&[&str]]) -> Option<Self> {
        let accounts = adding_accounts().await;
        let p = Pending::new(overrides).await?;
        let mut users = Vec::new();
        for titles in roles {
            let user = throwaway(&p.pool, "w4m").await;
            for title in *titles {
                grant(&p.pool, &user, title, true, true).await;
            }
            users.push(user);
        }
        let tokens = users.iter().map(token).collect();
        Some(Self { t: p.start().await, users, tokens, _accounts: accounts, groups_lock: OnceCell::new() })
    }

    /// The `i`-th account's token, as the request helpers take it.
    #[allow(clippy::unnecessary_wraps)]
    pub fn tok(&self, i: usize) -> Option<&str> {
        Some(self.tokens[i].as_str())
    }

    /// The `i`-th account's id.
    pub fn id(&self, i: usize) -> &str {
        &self.users[i].id
    }

    /// The pool.
    pub fn pool(&self) -> &MySqlPool {
        &self.t.pool
    }

    /// A JSON call as the `i`-th account (`None`: anonymous).
    pub async fn json(&self, method: &str, path: &str, who: Option<usize>, body: &Value) -> Res {
        self.t.json(method, &format!("{MC}/{path}"), who.and_then(|i| self.tok(i)), body).await
    }

    /// An active interest group made by the `i`-th account, named `name`:
    /// its id and code (removed with the account).
    pub async fn ig(&self, i: usize, name: &str) -> (String, String) {
        self.groups_lock.get_or_init(crate::groups::serial).await;
        let id = uuid::Uuid::new_v4().to_string();
        let code = format!("M{}", &uuid::Uuid::new_v4().simple().to_string()[..8]).to_uppercase();
        sqlx::query(
            "INSERT INTO interest_group (id, name, code, category, updated_by, updated_at, created_by, created_at, status)
             VALUES (?, ?, ?, 'others', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP(), 'active')",
        )
        .bind(&id)
        .bind(name)
        .bind(&code)
        .bind(self.id(i))
        .bind(self.id(i))
        .execute(self.pool())
        .await
        .unwrap();
        (id, code)
    }

    /// Makes the `i`-th account a learner of the group `ig`.
    pub async fn learner(&self, i: usize, ig: &str) {
        sqlx::query(
            "INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active)
             VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), 'LEARNER', 1)",
        )
        .bind(self.id(i))
        .bind(ig)
        .bind(self.id(i))
        .execute(self.pool())
        .await
        .unwrap();
    }

    /// A record of `content_type` by the `i`-th account, written directly; its id.
    pub async fn record(&self, i: usize, content_type: &str, title: &str, date: chrono::NaiveDate) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO media_content (id, content_type, title, date, time, campus, zone, performer, created_by,
             updated_by, created_at, updated_at)
             VALUES (?, ?, ?, ?, '10:00:00', 'CET', 'SOUTH', 'Ann', ?, ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
        )
        .bind(&id)
        .bind(content_type)
        .bind(title)
        .bind(date)
        .bind(self.id(i))
        .bind(self.id(i))
        .execute(self.pool())
        .await
        .unwrap();
        id
    }

    /// Removes the records, notifications and accounts.
    pub async fn finish(self) {
        let pool = self.t.pool.clone();
        let ids: Vec<&str> = self.users.iter().map(|u| u.id.as_str()).collect();
        let records: Vec<String> = platform::sql::query_as_in::<(String,)>(
            "SELECT id FROM media_content WHERE created_by IN ({ids})",
            &[],
            &ids,
        )
        .fetch_all(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|(id,)| id)
        .collect();
        for id in &ids {
            drop_broadcasts(&pool, "b.created_by = ? OR b.actor_id = ?", &[id, id]).await;
        }
        if !records.is_empty() {
            for sql in [
                "DELETE FROM notification WHERE entity_id IN ({ids})",
                "DELETE FROM system_action_log WHERE entity_id IN ({ids})",
                "DELETE FROM media_content WHERE id IN ({ids})",
            ] {
                platform::sql::query_in(sql, &[], &records).execute(&pool).await.unwrap();
            }
        }
        for id in &ids {
            let sql = "DELETE FROM notification WHERE user_id = ? OR created_by = ? OR actor_id = ?";
            sqlx::query(sql).bind(id).bind(id).bind(id).execute(&pool).await.unwrap();
        }
        for user in &self.users {
            drop_account(&pool, user).await;
        }
    }
}

/// One part of a multipart body: `(name, file name and type, bytes)`.
pub type Part<'a> = (&'a str, Option<(&'a str, &'a str)>, &'a [u8]);

/// A multipart call with these parts.
pub async fn send_parts(t: &TestApp, method: &str, path: &str, tok: Option<&str>, parts: &[Part<'_>]) -> Res {
    let boundary = "w4m-boundary";
    let mut body = Vec::new();
    for (name, file, data) in parts {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"").bytes());
        if let Some((file_name, content_type)) = file {
            body.extend(format!("; filename=\"{file_name}\"\r\nContent-Type: {content_type}").bytes());
        }
        body.extend(b"\r\n\r\n");
        body.extend(*data);
        body.extend(b"\r\n");
    }
    body.extend(format!("--{boundary}--\r\n").bytes());
    let req = request(method, &format!("{MC}/{path}"), tok)
        .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap();
    t.call(req).await
}

/// The audit rows about `id`: `(action, actor)`, oldest first.
pub async fn audits(pool: &MySqlPool, id: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT CAST(action_type AS CHAR), actor_user_id FROM system_action_log WHERE entity_id = ?
         ORDER BY created_at, CAST(action_type AS CHAR)",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The global broadcasts about record `id`: their dedupe keys.
pub async fn broadcasts(pool: &MySqlPool, id: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT dedupe_key FROM broadcast_notification WHERE entity_id = ? AND target_type = 'global'")
        .bind(id)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// The notifications about record `id`: their recipients.
pub async fn notified(pool: &MySqlPool, id: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT user_id FROM notification WHERE entity_id = ? ORDER BY user_id")
        .bind(id)
        .fetch_all(pool)
        .await
        .unwrap()
}
