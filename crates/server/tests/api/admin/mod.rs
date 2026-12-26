//! The `admin` crate's routes: capability grants (dynamic management),
//! the error log viewer, task reports and the Discord moderation pages.
//!
//! Each test acts as a fresh Admin ([`Staff`]); every row it writes is made
//! by that account or by accounts it adds, so dropping them at the end
//! takes the rows away (the foreign keys cascade).

mod discord;
mod error_log;
mod grants;
mod grants_lists;
mod task_report;

use std::path::Path;

use axum::http::StatusCode;
use serde_json::Value;
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard, RwLockReadGuard, RwLockWriteGuard};

use crate::common::{
    Fixture, Pending, Res, TestApp, adding_accounts, drop_account, every_account, grant, throwaway, token,
};

/// The seeded `Student` role.
pub const STUDENT: &str = "5d5f576c-deb8-4c4c-bb29-7d0b0e5e18ba";

/// An audit row: actor, subject, old data, new data.
pub type Audit = (String, Option<String>, Value, Value);

/// An [`Audit`] row as read, the data as text.
type AuditText = (String, Option<String>, Option<String>, Option<String>);

/// Held by a test while it grants a role title. Titles the seed lacks
/// (`Fellow`) are created by the first account given one and go with that
/// account, so tests granting them take turns.
static TITLES: Mutex<()> = Mutex::const_new(());

/// The account lock a test holds: adding accounts, or counting them all.
enum Accounts {
    Adding { _held: RwLockReadGuard<'static, ()> },
    Counting { _held: RwLockWriteGuard<'static, ()> },
}

/// A test's app and its fresh Admin.
pub struct Staff {
    pub t: TestApp,
    pub admin: Fixture,
    pub token: String,
    users: Vec<Fixture>,
    titles: Option<MutexGuard<'static, ()>>,
    _accounts: Accounts,
}

impl Staff {
    /// The default app, or `None` when DB tests are off.
    pub async fn start() -> Option<Self> {
        let accounts = Accounts::Adding { _held: adding_accounts().await };
        let t = TestApp::start().await?;
        Some(Self::on(t, accounts).await)
    }

    /// An app whose log folder setting (`LOGGER_DIR_PATH`) is `dir`.
    pub async fn with_logs(dir: &Path) -> Option<Self> {
        Self::logs(dir, Accounts::Adding { _held: adding_accounts().await }).await
    }

    /// As [`Staff::with_logs`], for a test that counts every account: no
    /// other test adds one meanwhile.
    pub async fn counting_with_logs(dir: &Path) -> Option<Self> {
        Self::logs(dir, Accounts::Counting { _held: every_account().await }).await
    }

    async fn logs(dir: &Path, accounts: Accounts) -> Option<Self> {
        let p = Pending::new(&[]).await?;
        let mut core = p.core().await;
        let mut settings = (*core.settings).clone();
        settings.logger_dir = Some(dir.to_path_buf());
        core.settings = std::sync::Arc::new(settings);
        let state = admin::AdminState::new(core.clone());
        let router = admin::router(state)
            .fallback(platform::http::not_found)
            .method_not_allowed_fallback(platform::http::method_not_allowed);
        let app = platform::http::with_layers(router, core.settings.request_timeout);
        let t = TestApp { app, pool: p.pool, media: p.media, upstream: p.upstream };
        Some(Self::on(t, accounts).await)
    }

    async fn on(t: TestApp, accounts: Accounts) -> Self {
        let admin = throwaway(&t.pool, "adm").await;
        grant(&t.pool, &admin, "Admins", true, true).await;
        let token = token(&admin);
        Self { t, admin, token, users: Vec::new(), titles: None, _accounts: accounts }
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.t.pool
    }

    /// A fresh account named `name`, holding `title` (verified) when given.
    pub async fn user(&mut self, tag: &str, name: &str, title: Option<&str>) -> Fixture {
        let user = throwaway(self.pool(), tag).await;
        sqlx::query("UPDATE `user` SET full_name = ? WHERE id = ?")
            .bind(name)
            .bind(&user.id)
            .execute(self.pool())
            .await
            .unwrap();
        if let Some(title) = title {
            if self.titles.is_none() {
                self.titles = Some(TITLES.lock().await);
            }
            grant(self.pool(), &user, title, true, true).await;
        }
        self.users.push(user.clone());
        user
    }

    /// A new role the Admin made: its id and title.
    pub async fn role(&self, title: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO role (id, title, is_execom_role, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, 0, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(title)
        .bind(&self.admin.id)
        .bind(&self.admin.id)
        .execute(self.pool())
        .await
        .unwrap();
        id
    }

    pub async fn get(&self, path: &str) -> Res {
        self.t.get(path, Some(&self.token)).await
    }

    pub async fn send(&self, method: &str, path: &str, body: &Value) -> Res {
        self.t.json(method, path, Some(&self.token), body).await
    }

    /// The audit rows with this action on `entity_id`, sorted by their text:
    /// rows written in the same second have no order of their own.
    pub async fn audits(&self, action: &str, entity_id: &str) -> Vec<Audit> {
        let mut rows: Vec<AuditText> = sqlx::query_as(
            "SELECT actor_user_id, subject_user_id, CAST(old_data AS CHAR), CAST(new_data AS CHAR)
             FROM system_action_log WHERE entity_id = ? AND action_type = ?",
        )
        .bind(entity_id)
        .bind(action)
        .fetch_all(self.pool())
        .await
        .unwrap();
        rows.sort();
        let json = |t: Option<String>| t.map_or(Value::Null, |t| serde_json::from_str(&t).unwrap());
        rows.into_iter().map(|(a, s, o, n)| (a, s, json(o), json(n))).collect()
    }

    /// Takes away the accounts the test made, the Admin last.
    pub async fn finish(self) {
        for user in &self.users {
            drop_account(self.pool(), user).await;
        }
        drop_account(self.pool(), &self.admin).await;
    }
}

/// Asserts a 400 whose `message` is exactly `message`.
#[track_caller]
pub fn assert_message(res: &Res, message: &Value) {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(&res.json["message"], message, "{}", res.json);
}
