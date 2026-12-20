//! The notification feed: the list, the badge, and the read, archive and
//! delete writes.
//!
//! Each test uses a user the seed put in no broadcast audience (no verified
//! organisation, no LEARNER IG link, no event interest, created or
//! co-owned event) and gives it a private audience: a deleted draft event
//! the user created, which `event_coowners` broadcasts reach and no event
//! list shows. Every notification and broadcast a test writes carries the
//! test's own category, and the rows that decide which user an offset names
//! carry an `ntf-` id, so offsets stay stable. A test cleans its rows first,
//! so it can run again on the same database.
//!
//! A `global` broadcast reaches every user: the test that writes one holds
//! [`GLOBAL`] for writing, and every other feed test holds it for reading.

mod audience;
mod list;
mod producers;
mod writes;

use chrono::{Duration, NaiveDateTime};
use platform::Core;
use serde_json::Value;
use sqlx::MySqlPool;
use tokio::sync::{RwLock, RwLockReadGuard};

use crate::common::{Fixture, Pending, Res, TestApp, pick, token};

/// Held for writing by the test that writes a `global` broadcast.
pub static GLOBAL: RwLock<()> = RwLock::const_new(());

/// Users the seed put in no broadcast audience (on `user u`). Rows with an
/// `ntf-` id are this module's own and do not count.
pub const LONER: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = u.id AND l.verified = 1)
    AND NOT EXISTS (SELECT 1 FROM user_ig_link l WHERE l.user_id = u.id AND l.assignment_type = 'LEARNER' AND l.is_active = 1)
    AND NOT EXISTS (SELECT 1 FROM events_interest l WHERE l.user_id = u.id AND l.id NOT LIKE 'ntf-%')
    AND NOT EXISTS (SELECT 1 FROM events e WHERE e.created_by = u.id AND e.id NOT LIKE 'ntf-%')
    AND NOT EXISTS (SELECT 1 FROM events_connection c WHERE c.entity_id = u.id AND c.entity_type = 'co_owner'
                    AND c.id NOT LIKE 'ntf-%')";

/// A 32-hex id, as Django's `UUIDField` stores one.
pub fn hex_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// The hyphenated form the feed shows.
pub fn shown(hex: &str) -> String {
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// One own row to insert.
#[derive(Debug, Clone)]
pub struct Own {
    pub id: String,
    pub kind: &'static str,
    pub at: NaiveDateTime,
    pub read: bool,
    pub archived: bool,
    pub expires: Option<NaiveDateTime>,
}

/// A test's user, token, private event and category.
pub struct Feed {
    pub t: TestApp,
    pub core: Core,
    pub user: Fixture,
    pub token: String,
    pub event: String,
    pub category: &'static str,
    /// Noon yesterday (UTC): rows are placed relative to it, so a few
    /// seconds or days later never cross a date by accident.
    pub base: NaiveDateTime,
    /// Holds `GLOBAL` shared, so the audience test runs alone.
    global_lock: Option<RwLockReadGuard<'static, ()>>,
}

impl Feed {
    /// The `offset`-th loner, cleaned, with a private event.
    pub async fn start(offset: u32, category: &'static str) -> Option<Self> {
        let global = GLOBAL.read().await;
        let p = Pending::new(&[]).await?;
        let core = p.core().await;
        let t = p.start().await;
        let user = pick(&t.pool, LONER, offset).await;
        let mut feed = Self::with(t, core, user, category).await;
        feed.global_lock = Some(global);
        Some(feed)
    }

    /// `user`, cleaned, with a private event (no lock taken).
    pub async fn with(t: TestApp, core: Core, user: Fixture, category: &'static str) -> Self {
        clean(&t.pool, &user.id, category).await;
        let event = private_event(&t.pool, &user.id).await;
        core.django_cache.delete(&[&notify::feed::badge::key(&user.id)]).await;
        let yesterday = chrono::Utc::now().date_naive() - Duration::days(1);
        let base = yesterday.and_hms_opt(12, 0, 0).unwrap();
        Self { token: token(&user), t, core, user, event, category, base, global_lock: None }
    }

    /// An unread own row of this test's category, `secs` after `base`.
    pub fn own(&self, secs: i64) -> Own {
        let at = self.base + Duration::seconds(secs);
        Own { id: hex_id(), kind: "TEST_KIND", at, read: false, archived: false, expires: None }
    }

    /// Inserts `row` for `user_id`; returns its id.
    pub async fn insert_for(&self, user_id: &str, row: &Own) -> String {
        sqlx::query(
            "INSERT INTO notification (id, user_id, title, description, created_at, created_by, type, category,
                 is_read, read_at, is_archived, expires_at, redirect_url, entity_type, entity_id)
             VALUES (?, ?, 'T own', 'own row', ?, ?, ?, ?, ?, ?, ?, ?, '/x', 'event', 'e1')",
        )
        .bind(&row.id)
        .bind(user_id)
        .bind(row.at)
        .bind(user_id)
        .bind(row.kind)
        .bind(self.category)
        .bind(row.read)
        .bind(row.read.then_some(row.at))
        .bind(row.archived)
        .bind(row.expires)
        .execute(&self.t.pool)
        .await
        .unwrap();
        row.id.clone()
    }

    /// Inserts `row` for the test's user.
    pub async fn insert(&self, row: &Own) -> String {
        self.insert_for(&self.user.id, row).await
    }

    /// A broadcast of this test's category to `target`, `secs` after `base`,
    /// expiring in a day (or `expired`).
    pub async fn broadcast(&self, target: (&str, &str), secs: i64, expired: bool) -> String {
        let id = hex_id();
        let at = self.base + Duration::seconds(secs);
        let expires = if expired { self.base } else { self.base + Duration::days(2) };
        sqlx::query(
            "INSERT INTO broadcast_notification (id, title, description, url, target_type, target_id, created_by,
                 created_at, expires_at, notif_type, category)
             VALUES (?, 'T broadcast', 'shared row', '/b', ?, ?, ?, ?, ?, 'TEST_KIND', ?)",
        )
        .bind(&id)
        .bind(target.0)
        .bind(target.1)
        .bind(&self.user.id)
        .bind(at)
        .bind(expires)
        .bind(self.category)
        .execute(&self.t.pool)
        .await
        .unwrap();
        id
    }

    /// A broadcast to this test's private event.
    pub async fn mine(&self, secs: i64) -> String {
        self.broadcast(("event_coowners", &self.event.clone()), secs, false).await
    }

    /// Writes the user's receipt for `broadcast` with `column` set.
    pub async fn receipt(&self, broadcast: &str, column: &str) {
        let sql = format!(
            "INSERT INTO broadcast_notification_read (id, broadcast_id, user_id, {column}) VALUES (?, ?, ?, ?)"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(hex_id())
            .bind(broadcast)
            .bind(&self.user.id)
            .bind(self.base)
            .execute(&self.t.pool)
            .await
            .unwrap();
    }

    /// `GET notification/` of this test's category plus `query`.
    pub async fn feed(&self, query: &str) -> Res {
        let sep = if query.is_empty() { "" } else { "&" };
        self.t.get(&format!("notification/?category={}{sep}{query}", self.category), Some(&self.token)).await
    }

    /// The ids of the feed page, in order.
    pub async fn ids(&self, query: &str) -> Vec<String> {
        let res = self.feed(query).await;
        res.ok()["results"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect()
    }

    /// A JSON call with the test's token.
    pub async fn call(&self, method: &str, path: &str, body: &Value) -> Res {
        self.t.json(method, path, Some(&self.token), body).await
    }
}

/// Removes what earlier runs of a test wrote.
pub async fn clean(pool: &MySqlPool, user_id: &str, category: &str) {
    let steps = [
        "DELETE r FROM broadcast_notification_read r JOIN broadcast_notification b ON b.id = r.broadcast_id
         WHERE b.category = ?",
        "DELETE FROM broadcast_notification WHERE category = ?",
    ];
    for sql in steps {
        sqlx::query(sql).bind(category).execute(pool).await.unwrap();
    }
    let steps = [
        "DELETE FROM broadcast_notification_read WHERE user_id = ?",
        "DELETE FROM notification WHERE user_id = ?",
        "DELETE FROM events_interest WHERE user_id = ? AND id LIKE 'ntf-%'",
        "DELETE FROM events_connection WHERE entity_id = ? AND id LIKE 'ntf-%'",
        "DELETE FROM events WHERE created_by = ? AND id LIKE 'ntf-%'",
    ];
    for sql in steps {
        sqlx::query(sql).bind(user_id).execute(pool).await.unwrap();
    }
}

/// A deleted draft event created by `user_id`: no event list shows it.
pub async fn private_event(pool: &MySqlPool, user_id: &str) -> String {
    let id = format!("ntf-{}", hex_id());
    sqlx::query(
        "INSERT INTO events (id, name, title, created_by, updated_by, created_at, updated_at, start_datetime,
             end_datetime, organiser_type, status, deleted_at)
         VALUES (?, 'ntf', 'ntf private audience', ?, ?, NOW(), NOW(), NOW(), NOW() + INTERVAL 1 HOUR, 'admin', 'draft', NOW())",
    )
    .bind(&id)
    .bind(user_id)
    .bind(user_id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// `(is_read, read_at set, is_archived)` of an own row.
pub async fn own_state(pool: &MySqlPool, id: &str) -> (bool, bool, bool) {
    sqlx::query_as("SELECT is_read <> 0, read_at IS NOT NULL, is_archived <> 0 FROM notification WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `(read_at, archived_at)` of the user's receipts for `broadcast`, one per row.
pub async fn receipts(
    pool: &MySqlPool,
    user_id: &str,
    broadcast: &str,
) -> Vec<(Option<NaiveDateTime>, Option<NaiveDateTime>)> {
    sqlx::query_as(
        "SELECT read_at, archived_at FROM broadcast_notification_read WHERE user_id = ? AND broadcast_id = ?",
    )
    .bind(user_id)
    .bind(broadcast)
    .fetch_all(pool)
    .await
    .unwrap()
}
