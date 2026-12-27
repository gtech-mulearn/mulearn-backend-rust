//! The grant tables (roles-as-data plan, steps 3 to 9): the seed and its
//! check, decisions from the tables in each access source, and the access
//! editor.
//!
//! The tests run one at a time ([`LOCK`]) on their own Django cache (Redis
//! db 9), so the global grants version is theirs; the seed test empties the
//! grant tables. They also hold the capability tests' lock, so no capability
//! row changes between a seed and its check. Every role they make belongs to
//! a throwaway actor: dropping it cascades the roles, their grants and links.

mod decide;
mod editor_guard;
mod editor_read;
mod editor_rules;
mod editor_undo;
mod editor_write;
mod expiry_reads;
mod seed;

use platform::Core;
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard, RwLockReadGuard};

use crate::common::{Fixture, Pending, TestApp, adding_accounts, drop_account, grant, throwaway, token};

/// One test at a time.
static LOCK: Mutex<()> = Mutex::const_new(());

/// A Django cache no other test reads.
const DJANGO_CACHE: &str = "redis://127.0.0.1:6390/9";

/// The editor's prefix.
pub const E: &str = "/api/v1/dashboard/access";

/// The actions of the access audit rows about `role` and `user`, oldest first.
pub async fn audit_actions(pool: &MySqlPool, role: Option<&str>, user: Option<&str>) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT action FROM access_audit WHERE (? IS NULL OR role_id = ?) AND (? IS NULL OR user_id = ?)
         ORDER BY created_at, id",
    )
    .bind(role)
    .bind(role)
    .bind(user)
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// A started app, a second core on the same Redis (its invalidations reach
/// the app), and the throwaway accounts.
pub struct Access {
    pub pool: MySqlPool,
    pub core: Core,
    pub app: TestApp,
    pub actor: Fixture,
    users: Vec<Fixture>,
    igs: std::sync::Mutex<Vec<String>>,
    _accounts: RwLockReadGuard<'static, ()>,
    _caps: MutexGuard<'static, ()>,
    _lock: MutexGuard<'static, ()>,
}

impl Access {
    /// An app with these settings, or `None` when DB tests are off.
    pub async fn start(overrides: &[(&str, &str)]) -> Option<Self> {
        let lock = LOCK.lock().await;
        let caps = crate::capabilities::LOCK.lock().await;
        let accounts = adding_accounts().await;
        let mut settings = vec![("MULEARN_RS_DJANGO_CACHE_REDIS", DJANGO_CACHE)];
        settings.extend_from_slice(overrides);
        let pending = Pending::new(&settings).await?;
        let core = pending.core().await;
        let pool = pending.pool.clone();
        let actor = throwaway(&pool, "acc").await;
        let app = pending.start().await;
        Some(Self {
            pool,
            core,
            app,
            actor,
            users: Vec::new(),
            igs: std::sync::Mutex::default(),
            _accounts: accounts,
            _caps: caps,
            _lock: lock,
        })
    }

    /// Makes the actor an Admin by title (what decides in code mode) and
    /// returns their token.
    pub async fn admin(&self) -> String {
        grant(&self.pool, &self.actor, "Admins", true, true).await;
        self.core.permissions.invalidate(&self.actor.id).await;
        token(&self.actor)
    }

    /// Gives the actor a direct grant of every permission (what decides in
    /// grants mode, whatever the seed left) and returns their token.
    pub async fn admin_by_grants(&self) -> String {
        for permission in platform::permission::Permission::ALL {
            sqlx::query(
                "INSERT INTO user_grant (id, user_id, permission, scope_rule, reason, created_at)
                 VALUES (UUID(), ?, ?, 'everywhere', 'test', UTC_TIMESTAMP())",
            )
            .bind(&self.actor.id)
            .bind(permission.name())
            .execute(&self.pool)
            .await
            .unwrap();
        }
        self.core.permissions.invalidate(&self.actor.id).await;
        token(&self.actor)
    }

    /// A throwaway account, dropped by [`finish`](Self::finish).
    pub async fn user(&mut self, tag: &str) -> Fixture {
        let user = throwaway(&self.pool, tag).await;
        self.users.push(user.clone());
        user
    }

    /// A new role the actor made, with this title and scope kind.
    pub async fn role(&self, title: &str, scope_kind: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO role (id, title, scope_kind, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(title)
        .bind(scope_kind)
        .bind(&self.actor.id)
        .bind(&self.actor.id)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// The id of the seeded role titled `title`.
    pub async fn role_titled(&self, title: &str) -> String {
        sqlx::query_scalar("SELECT id FROM role WHERE title = ? ORDER BY id LIMIT 1")
            .bind(title)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// A new active interest group the actor made: `(id, code)`.
    pub async fn ig(&self) -> (String, String) {
        // Sorts last by id and by name, so tests that pick seeded groups by
        // either never see it, even when a failed run leaves it behind.
        let tail = uuid::Uuid::new_v4().simple().to_string();
        let id = format!("ffffffff-ffff-4fff-8fff-{}", &tail[..12]);
        let code = format!("ac{}", &tail[..6]);
        sqlx::query(
            "INSERT INTO interest_group (id, name, code, category, status, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, 'others', 'active', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(format!("zz Access test {code}"))
        .bind(&code)
        .bind(&self.actor.id)
        .bind(&self.actor.id)
        .execute(&self.pool)
        .await
        .unwrap();
        self.igs.lock().unwrap().push(id.clone());
        (id, code)
    }

    /// Grants `permission` to the role, then makes every app reload grants.
    pub async fn grant_role(&self, role_id: &str, permission: &str, rule: &str) {
        sqlx::query(
            "INSERT INTO role_grant (id, role_id, permission, scope_rule, created_by, created_at)
             VALUES (UUID(), ?, ?, ?, ?, UTC_TIMESTAMP())",
        )
        .bind(role_id)
        .bind(permission)
        .bind(rule)
        .bind(&self.actor.id)
        .execute(&self.pool)
        .await
        .unwrap();
        self.core.permissions.grants_changed().await;
    }

    /// Gives `user` a held link to the role (in interest group `ig`), and
    /// drops their cached decisions.
    pub async fn link(&self, user: &Fixture, role_id: &str, ig: Option<&str>) {
        sqlx::query(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary, ig_id)
             VALUES (UUID(), ?, ?, 1, ?, UTC_TIMESTAMP(), 1, 0, ?)",
        )
        .bind(&user.id)
        .bind(role_id)
        .bind(&self.actor.id)
        .bind(ig)
        .execute(&self.pool)
        .await
        .unwrap();
        self.core.permissions.invalidate(&user.id).await;
    }

    /// Runs `sql` with the user's id bound once, then drops their cached decisions.
    pub async fn change(&self, user: &Fixture, sql: &str) {
        sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).bind(&user.id).execute(&self.pool).await.unwrap();
        self.core.permissions.invalidate(&user.id).await;
    }

    /// Drops the accounts, and with them the roles, grants and links they
    /// made, then the groups [`Access::ig`] made.
    pub async fn finish(self) {
        for user in &self.users {
            drop_account(&self.pool, user).await;
        }
        drop_account(&self.pool, &self.actor).await;
        let igs = std::mem::take(&mut *self.igs.lock().unwrap());
        for ig in igs {
            sqlx::query("DELETE FROM interest_group WHERE id = ?").bind(ig).execute(&self.pool).await.unwrap();
        }
    }
}
