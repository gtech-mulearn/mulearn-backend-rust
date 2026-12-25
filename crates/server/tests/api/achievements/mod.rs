//! Achievements (`dashboard/achievement/*`): the catalog, rules, claiming,
//! issuing and revoking, the logs, the public list and bulk issue.
//!
//! Achievements are global, so the tests hold [`Ach`]'s lock, name what
//! they create with [`MARK`] and remove it (the holdings, rules, grants and
//! audit rows go with it). The seed's Admin, a user given the Achievement
//! Management capability (a `dynamic_user` row the test writes) and a user
//! with neither act; the learners are picked by offset.

mod bulk;
mod bulk_claim;
mod catalog;
mod claims;
mod holders;
mod issuing;
mod rules;

use serde_json::{Value, json};
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard};

use crate::common::{Fixture, Pending, Res, TestApp, admin, pick, token};

/// The routes' prefix (under `/api/v1/`).
pub const ACH: &str = "dashboard/achievement";
/// Names of the achievements the tests create.
pub const MARK: &str = "W2A ";
/// The credential issuer the app is configured with.
pub const ISSUER: &str = "https://vc.example";
/// The capability the admin routes take.
const KIND: &str = "Achievement Management";

/// Active users with no Admins link (on `user u`).
pub const PLAIN: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                    WHERE rl.user_id = u.id AND r.title = 'Admins')";

static LOCK: Mutex<()> = Mutex::const_new(());

/// A test's actors.
pub struct Ach {
    pub t: TestApp,
    pub admin: Fixture,
    pub admin_token: String,
    pub holder: Fixture,
    pub holder_token: String,
    pub plain: Fixture,
    pub plain_token: String,
    _lock: MutexGuard<'static, ()>,
}

impl Ach {
    /// The Admin, a capability holder and a plain user; no test rows left.
    pub async fn start() -> Option<Self> {
        let lock = LOCK.lock().await;
        let p = Pending::new(&[("QSEVERSE_BASE_URL", ISSUER)]).await?;
        let core = p.core().await;
        let t = p.start().await;
        let admin = admin(&t.pool).await;
        let holder = pick(&t.pool, PLAIN, 40).await;
        let plain = pick(&t.pool, PLAIN, 41).await;
        tidy(&t.pool).await;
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
            plain,
            _lock: lock,
        })
    }

    /// A JSON call as the capability holder.
    pub async fn holder(&self, method: &str, path: &str, body: &Value) -> Res {
        self.t.json(method, &format!("{ACH}/{path}"), Some(&self.holder_token), body).await
    }

    /// A JSON call as `who`.
    pub async fn as_(&self, who: &str, method: &str, path: &str, body: &Value) -> Res {
        self.t.json(method, &format!("{ACH}/{path}"), Some(who), body).await
    }

    /// A GET as `who`.
    pub async fn get(&self, who: &str, path: &str) -> Res {
        self.t.get(&format!("{ACH}/{path}"), Some(who)).await
    }

    /// Inserts an achievement named [`MARK`] + `name`; its id.
    pub async fn achievement(&self, name: &str, has_vc: bool) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO achievement (id, name, description, icon, has_vc, tags, type, updated_by, updated_at,
                                      created_by, created_at)
             VALUES (?, ?, 'W2A test', '', ?, '[]', 'badge', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(format!("{MARK}{name}"))
        .bind(has_vc)
        .bind(&self.admin.id)
        .bind(&self.admin.id)
        .execute(&self.t.pool)
        .await
        .unwrap();
        id
    }

    /// Inserts a rule; its id.
    pub async fn rule(
        &self,
        achievement: &str,
        version: i32,
        rule_type: &str,
        conditions: &Value,
        active: bool,
    ) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO achievement_rule (id, achievement_id, version, rule_type, conditions, is_active, created_by,
                                           created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(achievement)
        .bind(version)
        .bind(rule_type)
        .bind(conditions.to_string())
        .bind(active)
        .bind(&self.admin.id)
        .execute(&self.t.pool)
        .await
        .unwrap();
        id
    }

    /// Gives `user` the achievement directly, with `vc_url`.
    pub async fn hold(&self, user: &Fixture, achievement: &str, vc_url: &str) {
        sqlx::query(
            "INSERT INTO user_achievements_log (id, user_id, achievement_id, is_issued, vc_url, updated_by, updated_at,
                                                created_by, created_at, rule_version)
             VALUES (UUID(), ?, ?, 1, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP(), 0)",
        )
        .bind(&user.id)
        .bind(achievement)
        .bind(vc_url)
        .bind(&user.id)
        .bind(&user.id)
        .execute(&self.t.pool)
        .await
        .unwrap();
    }

    /// How many holdings `user` has of `achievement`.
    pub async fn holdings(&self, user: &Fixture, achievement: &str) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM user_achievements_log WHERE user_id = ? AND achievement_id = ?")
            .bind(&user.id)
            .bind(achievement)
            .fetch_one(&self.t.pool)
            .await
            .unwrap()
    }

    /// The status of `user`'s grant of `achievement`.
    pub async fn grant_status(&self, user: &Fixture, achievement: &str) -> Option<String> {
        sqlx::query_scalar("SELECT status FROM achievement_eligibility_grant WHERE user_id = ? AND achievement_id = ?")
            .bind(&user.id)
            .bind(achievement)
            .fetch_optional(&self.t.pool)
            .await
            .unwrap()
    }

    /// The audit actions on `user`'s `achievement`, oldest first, with their
    /// rule version and metadata.
    pub async fn audits(&self, user: &Fixture, achievement: &str) -> Vec<(String, Option<i32>, Value)> {
        let rows: Vec<(String, Option<i32>, Option<platform::json_text::JsonText>)> = sqlx::query_as(
            "SELECT action, rule_version, CAST(metadata AS CHAR) FROM achievement_audit_log
             WHERE user_id = ? AND achievement_id = ? ORDER BY created_at, id",
        )
        .bind(&user.id)
        .bind(achievement)
        .fetch_all(&self.t.pool)
        .await
        .unwrap();
        rows.into_iter().map(|(a, v, m)| (a, v, m.map_or(Value::Null, |m| m.0))).collect()
    }

    /// Removes what the test wrote.
    pub async fn done(self) {
        tidy(&self.t.pool).await;
    }
}

/// Removes the test achievements (their rows cascade) and capability rows.
pub async fn tidy(pool: &MySqlPool) {
    sqlx::query("DELETE FROM achievement WHERE name LIKE CONCAT(?, '%')").bind(MARK).execute(pool).await.unwrap();
    sqlx::query("DELETE FROM dynamic_user WHERE type = ? AND created_by = user_id")
        .bind(KIND)
        .execute(pool)
        .await
        .unwrap();
}

/// The `name` row of `list/`.
pub fn listed<'a>(list: &'a Value, name: &str) -> Option<&'a Value> {
    let full = format!("{MARK}{name}");
    list.as_array().unwrap().iter().find(|a| a["name"] == json!(full))
}
