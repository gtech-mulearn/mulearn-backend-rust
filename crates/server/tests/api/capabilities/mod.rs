//! `platform::capability` writes (wave 5a, no route yet): grants, re-points
//! and revokes in the caller's transaction, their audit rows, the row locks
//! that queue two Admins writing the same grant (W5-DYN-5), and the cache
//! bump after the commit only.
//!
//! The tests run one at a time ([`LOCK`]) on their own Django cache (Redis
//! db 7), so the version key they read is theirs. Every row they write
//! hangs off a throwaway actor: dropping it at the end cascades the roles
//! and grants it made.

mod changes;
mod commits;
mod grants;

use platform::Core;
use platform::capability::{Capabilities, Change, Grantee};
use serde_json::Value;
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard, RwLockReadGuard};

use crate::common::{Fixture, Pending, adding_accounts, drop_account, throwaway};

/// One test at a time: they share the version key on [`DJANGO_CACHE`].
pub static LOCK: Mutex<()> = Mutex::const_new(());

/// A Django cache no other test reads.
const DJANGO_CACHE: &str = "redis://127.0.0.1:6390/7";

/// The seeded `Student` role.
pub const STUDENT: &str = "5d5f576c-deb8-4c4c-bb29-7d0b0e5e18ba";

/// What a test writes with: a pool, the shared dependencies and the actor.
pub struct Cap {
    pub pool: MySqlPool,
    pub core: Core,
    pub actor: Fixture,
    users: Vec<Fixture>,
    _accounts: RwLockReadGuard<'static, ()>,
    _lock: MutexGuard<'static, ()>,
}

/// A grant row: type, role or user, created_by, updated_by, and whether
/// both stamps are the same.
pub type Row = (String, String, String, String, bool);

/// An audit row: actor, subject, entity name, old data, new data.
pub type Audit = (String, Option<String>, String, Option<Value>, Option<Value>);

/// An [`Audit`] row as read, the data as text.
type AuditText = (String, Option<String>, String, Option<String>, Option<String>);

impl Cap {
    /// The actor on a fresh account, or `None` when DB tests are off.
    pub async fn start() -> Option<Self> {
        let lock = LOCK.lock().await;
        let accounts = adding_accounts().await;
        let p = Pending::new(&[("MULEARN_RS_DJANGO_CACHE_REDIS", DJANGO_CACHE)]).await?;
        let core = p.core().await;
        let actor = throwaway(&p.pool, "cap").await;
        Some(Self { pool: p.pool, core, actor, users: Vec::new(), _accounts: accounts, _lock: lock })
    }

    /// The loader the writes go through.
    pub fn caps(&self) -> &Capabilities {
        self.core.permissions.capabilities()
    }

    /// A change by the actor in a new transaction.
    pub async fn change(&self) -> Change<'static> {
        self.caps().change(self.pool.begin().await.unwrap(), &self.actor.id)
    }

    /// A new role the actor made: its id and title. `label` makes it an
    /// interest group's member label.
    pub async fn role(&self, tag: &str, label: bool) -> (String, String) {
        let id = uuid::Uuid::new_v4().to_string();
        let title = format!("rs-cap-{tag}-{}", &id[..8]);
        let description = label.then(|| format!("{title} Interest Group Member"));
        sqlx::query(
            "INSERT INTO role (id, title, description, is_execom_role, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, 0, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(&title)
        .bind(description)
        .bind(&self.actor.id)
        .bind(&self.actor.id)
        .execute(&self.pool)
        .await
        .unwrap();
        (id, title)
    }

    /// A fresh account, dropped by [`Self::finish`].
    pub async fn user(&mut self, tag: &str) -> Fixture {
        let user = throwaway(&self.pool, tag).await;
        self.users.push(user.clone());
        user
    }

    /// Takes away every account the test made, and with the actor's the
    /// roles and grants it made.
    pub async fn finish(self) {
        for user in &self.users {
            drop_account(&self.pool, user).await;
        }
        drop_account(&self.pool, &self.actor).await;
    }

    /// Grant `id` of this table, as committed.
    pub async fn row(&self, grantee: Grantee, id: &str) -> Option<Row> {
        let sql = match grantee {
            Grantee::Role => {
                "SELECT type, role, created_by, updated_by, created_at = updated_at FROM dynamic_role WHERE id = ?"
            }
            Grantee::User => {
                "SELECT type, user_id, created_by, updated_by, created_at = updated_at FROM dynamic_user WHERE id = ?"
            }
        };
        sqlx::query_as(sql).bind(id).fetch_optional(&self.pool).await.unwrap()
    }

    /// How many grants of type `kind` name `target`.
    pub async fn count(&self, grantee: Grantee, kind: &str, target: &str) -> i64 {
        let sql = match grantee {
            Grantee::Role => "SELECT COUNT(*) FROM dynamic_role WHERE type = ? AND role = ?",
            Grantee::User => "SELECT COUNT(*) FROM dynamic_user WHERE type = ? AND user_id = ?",
        };
        sqlx::query_scalar(sql).bind(kind).bind(target).fetch_one(&self.pool).await.unwrap()
    }

    /// The audit rows with this action on grant `id`.
    pub async fn audits(&self, action: &str, id: &str) -> Vec<Audit> {
        let rows: Vec<AuditText> = sqlx::query_as(
            "SELECT actor_user_id, subject_user_id, entity_name, CAST(old_data AS CHAR), CAST(new_data AS CHAR)
             FROM system_action_log WHERE entity_id = ? AND action_type = ?",
        )
        .bind(id)
        .bind(action)
        .fetch_all(&self.pool)
        .await
        .unwrap();
        let json = |text: Option<String>| text.map(|t| serde_json::from_str(&t).unwrap());
        rows.into_iter().map(|(a, s, e, old, new)| (a, s, e, json(old), json(new))).collect()
    }
}
