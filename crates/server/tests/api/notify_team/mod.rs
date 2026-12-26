//! The team's announcement tools: list, create, edit, delete, send to
//! everyone, and the activity log.
//!
//! Team rows are global, so every feed's badge counts them: each test holds
//! the feed tests' [`GLOBAL`] lock for writing and deletes what it wrote.
//! The seed's Admin acts as a verified Admin; a user without team roles is
//! given the Push Notifications capability (a `dynamic_user` row the test
//! writes and removes), and another one gets nothing.

mod broadcasts;
mod list_filters;
mod send;

use serde_json::Value;
use tokio::sync::RwLockWriteGuard;

use crate::common::{Fixture, Pending, Res, TestApp, admin, pick, token};
use crate::notify_feed::GLOBAL;

/// Active users with no team role from the seed (on `user u`): the links a
/// test gives are created by the user and left out.
const TEAMLESS: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id
                    AND rl.created_by <> rl.user_id AND r.title IN ('Admins', 'Fellow', 'Associate'))";

/// A log row's action, remarks, old and new data as text.
type LogText = (String, Option<String>, Option<String>, Option<String>);

/// The capability the routes need.
const KIND: &str = "Push Notifications";

/// A test's actors.
pub struct Team {
    pub t: TestApp,
    pub admin: Fixture,
    pub admin_token: String,
    pub holder: Fixture,
    pub holder_token: String,
    pub plain_token: String,
    _global: RwLockWriteGuard<'static, ()>,
}

impl Team {
    /// The Admin, the `offset`-th teamless user as capability holder and
    /// the next one as a user without access; every team row cleaned.
    pub async fn start(offset: u32) -> Option<Self> {
        Self::start_with(offset, &[]).await
    }

    /// [`Team::start`] with these app settings.
    pub async fn start_with(offset: u32, overrides: &[(&str, &str)]) -> Option<Self> {
        let global = GLOBAL.write().await;
        let p = Pending::new(overrides).await?;
        let core = p.core().await;
        let t = p.start().await;
        let admin = admin(&t.pool).await;
        let holder = pick(&t.pool, TEAMLESS, offset).await;
        let plain = pick(&t.pool, TEAMLESS, offset + 1).await;
        clean(&t.pool).await;
        // Log rows keep whole seconds: an earlier test's row about the same
        // shared entity (every announcement, the push settings) would tie
        // with this test's own.
        sqlx::query(
            "DELETE FROM system_action_log WHERE (entity_id, action_type)
             IN (('all', 'NOTIF_BROADCAST_DEL_ALL'), ('config', 'PUSH_CONFIG_UPDATE'))",
        )
        .execute(&t.pool)
        .await
        .unwrap();
        sqlx::query("DELETE FROM dynamic_user WHERE type = ? AND created_by = user_id")
            .bind(KIND)
            .execute(&t.pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO dynamic_user (id, type, user_id, updated_by, updated_at, created_by, created_at)
             VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(KIND)
        .bind(&holder.id)
        .bind(&holder.id)
        .bind(&holder.id)
        .execute(&t.pool)
        .await
        .unwrap();
        core.django_cache.delete(&["dynamic_access:version"]).await;
        Some(Self {
            admin_token: token(&admin),
            holder_token: token(&holder),
            plain_token: token(&plain),
            t,
            admin,
            holder,
            _global: global,
        })
    }

    /// A JSON call as the Admin.
    pub async fn admin(&self, method: &str, path: &str, body: &Value) -> Res {
        self.t.json(method, path, Some(&self.admin_token), body).await
    }

    /// A JSON call as the capability holder.
    pub async fn holder(&self, method: &str, path: &str, body: &Value) -> Res {
        self.t.json(method, path, Some(&self.holder_token), body).await
    }

    /// The newest `action` log row about `entity_id` (several land in one
    /// second): action, remarks, old and new data.
    pub async fn last_log(&self, entity_id: &str, action: &str) -> Option<(String, Option<String>, Value, Value)> {
        let row: Option<LogText> = sqlx::query_as(
            "SELECT CAST(action_type AS CHAR), remarks, CAST(old_data AS CHAR), CAST(new_data AS CHAR)
             FROM system_action_log WHERE entity_id = ? AND action_type = ? ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(entity_id)
        .bind(action)
        .fetch_optional(&self.t.pool)
        .await
        .unwrap();
        let json = |t: Option<String>| t.map_or(Value::Null, |t| serde_json::from_str(&t).unwrap());
        row.map(|(a, r, o, n)| (a, r, json(o), json(n)))
    }

    /// How many log rows name `entity_id`.
    pub async fn log_count(&self, entity_id: &str) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM system_action_log WHERE entity_id = ?")
            .bind(entity_id)
            .fetch_one(&self.t.pool)
            .await
            .unwrap()
    }
}

/// Deletes every team row and its receipts (the seed has none).
pub async fn clean(pool: &sqlx::MySqlPool) {
    crate::common::drop_broadcasts(pool, notify::team::TEAM_ROW, &[]).await;
}
