//! Wave 5 karma vouchers (`crates/vouchers`).
//!
//! Every test makes its own accounts ([`Crew`]): an Admin who issues, two
//! holders and a staff account without the `voucher.*` actions, plus its own tasks
//! marked with a fresh [`mark`]. Removing the accounts removes their tasks
//! and vouchers (foreign keys) and the audit rows they wrote.

mod access;
mod import;
mod reads;
mod writes;

use axum::body::Body;
use axum::http::header;
use serde_json::{Value, json};
use sqlx::MySqlPool;
use tokio::sync::RwLockReadGuard;

use crate::common::{Fixture, Pending, Res, TestApp, adding_accounts, drop_account, grant, request, throwaway, token};

/// The routes' prefix under `/api/v1/`.
pub const KV: &str = "dashboard/karma-voucher";

/// The mail job.
pub const MAIL: &str = vouchers::mail::TASK;

/// The documented path of `path` under the prefix, for
/// [`crate::openapi::conforms`].
pub fn op(path: &str) -> String {
    format!("{}/{path}", vouchers::PREFIX)
}

/// A fresh mark: `w5v<8 hex>`.
pub fn mark() -> String {
    format!("w5v{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// The admin, holders and plain staff of one test.
pub const ADMIN: usize = 0;
/// The first holder.
pub const HOLDER: usize = 1;
/// The second holder.
pub const OTHER: usize = 2;
/// Staff without the `voucher.*` actions.
pub const PLAIN: usize = 3;

/// A test's app, accounts and mark.
pub struct Crew {
    pub t: TestApp,
    pub users: Vec<Fixture>,
    pub mark: String,
    tokens: Vec<String>,
    _accounts: RwLockReadGuard<'static, ()>,
}

impl Crew {
    /// The app and the four accounts.
    pub async fn start() -> Option<Self> {
        let accounts = adding_accounts().await;
        let p = Pending::new(&[]).await?;
        let mut users = Vec::new();
        for roles in [&["Admins"][..], &[], &[], &["IG Lead"]] {
            let user = throwaway(&p.pool, "w5v").await;
            for title in roles {
                grant(&p.pool, &user, title, true, true).await;
            }
            users.push(user);
        }
        let tokens = users.iter().map(token).collect();
        Some(Self { t: p.start().await, users, mark: mark(), tokens, _accounts: accounts })
    }

    /// The `i`-th account's token.
    #[allow(clippy::unnecessary_wraps)]
    pub fn tok(&self, i: usize) -> Option<&str> {
        Some(self.tokens[i].as_str())
    }

    /// The `i`-th account's id.
    pub fn id(&self, i: usize) -> &str {
        &self.users[i].id
    }

    /// The `i`-th account's muid.
    pub fn muid(&self, i: usize) -> &str {
        &self.users[i].muid
    }

    /// The pool.
    pub fn pool(&self) -> &MySqlPool {
        &self.t.pool
    }

    /// A JSON call as the `i`-th account.
    pub async fn json(&self, method: &str, path: &str, who: usize, body: &Value) -> Res {
        self.t.json(method, &format!("{KV}/{path}"), self.tok(who), body).await
    }

    /// A GET as the `i`-th account.
    pub async fn get(&self, path: &str, who: usize) -> Res {
        self.t.get(&format!("{KV}/{path}"), self.tok(who)).await
    }

    /// A task of the admin, `#<mark><suffix>`, deleted or not: its id and hashtag.
    pub async fn task(&self, suffix: &str, deleted: bool) -> (String, String) {
        let id = uuid::Uuid::new_v4().to_string();
        let hashtag = format!("#{}{suffix}", self.mark);
        sqlx::query(
            "INSERT INTO task_list (id, hashtag, title, type_id, is_deleted, updated_by, updated_at, created_by,
             created_at) VALUES (?, ?, ?, (SELECT id FROM task_type ORDER BY id LIMIT 1), ?, ?, UTC_TIMESTAMP(), ?,
             UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(&hashtag)
        .bind(format!("{} task {suffix}", self.mark))
        .bind(deleted)
        .bind(self.id(ADMIN))
        .bind(self.id(ADMIN))
        .execute(self.pool())
        .await
        .unwrap();
        (id, hashtag)
    }

    /// Creates a voucher through the route; its response.
    pub async fn create(&self, holder: usize, hashtag: &str, month: &str, week: &str) -> Value {
        let body = json!({"user": self.muid(holder), "task": hashtag, "karma": 25, "month": month, "week": week});
        let res = self.json("POST", "create/", ADMIN, &body).await;
        res.ok().clone()
    }

    /// Sets `claimed` on a voucher directly (the bot's claim).
    pub async fn claim(&self, id: &str) {
        sqlx::query("UPDATE voucher_log SET claimed = 1 WHERE id = ?").bind(id).execute(self.pool()).await.unwrap();
    }

    /// The audit rows of the voucher `code`: action and actor.
    pub async fn audit(&self, code: &str) -> Vec<(String, String)> {
        sqlx::query_as(
            "SELECT action_type, actor_user_id FROM system_action_log WHERE entity_name = 'voucher_log'
             AND entity_id = ? ORDER BY created_at, action_type",
        )
        .bind(code)
        .fetch_all(self.pool())
        .await
        .unwrap()
    }

    /// Removes the accounts, with their tasks, vouchers and audit rows.
    pub async fn finish(self) {
        let pool = self.t.pool.clone();
        for user in &self.users {
            drop_account(&pool, user).await;
        }
    }
}

/// A multipart call with one file part `voucher_log`.
pub async fn upload(c: &Crew, who: usize, field: &str, file: &[u8]) -> Res {
    let (content_type, body) = crate::common::multipart(field, Some("v.xlsx"), platform::sheet::XLSX, file);
    let req = request("POST", &format!("{KV}/import/"), c.tok(who))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    c.t.call(req).await
}
