//! The zonal and district dashboards (`dashboard/zonal/*`, `dashboard/district/*`), the enabler workspace
//! (`dashboard/enabler/*`) and the campus pages (`dashboard/campus/*`) against a small world each test builds
//! ([`World`]): zones, districts and colleges named `W3ZD …` with ids `w3zd-…` (they sort after every seeded
//! id, so no other suite's first-row pick meets them), throwaway members, wallets, levels, karma logs, role
//! links and notes.
//!
//! Every row a world writes is created by its owner, a throwaway account, or belongs to one of its
//! throwaway members: dropping them removes all of it (the foreign keys cascade), and a world first sweeps
//! what a failed run left. Worlds hold [`LOCK`]: region ranks are platform-wide, so two worlds at once
//! would rank against each other.

mod access;
mod college_world;
mod colleges;
mod details;
mod enabler;
mod enabler_notes;
mod enabler_reads;
mod levels;
mod manage;
mod staff_access;
mod staff_home;
mod staff_pages;
mod staff_students;
mod students;
mod top;

use std::io::Read as _;

use campus::region::Kind;
use chrono::{Duration, NaiveDateTime, Timelike as _, Utc};
use serde_json::Value;
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard, RwLockReadGuard};

use crate::common::{Fixture, Res, adding_accounts, drop_account, run_start, throwaway, token};

static LOCK: Mutex<()> = Mutex::const_new(());

/// The seven routes of `kind`, as `dashboard/<segment>/<path>`.
pub fn paths(kind: Kind) -> Vec<String> {
    let p = format!("dashboard/{}", kind.segment());
    [kind.details_path(), kind.top_path(), "student-level/", "student-details/", "student-details/csv/"]
        .into_iter()
        .chain(["college-details/", "college-details/csv/"])
        .map(|path| format!("{p}/{path}"))
        .collect()
}

/// The fourteen routes.
pub fn every_path() -> Vec<String> {
    Kind::BOTH.into_iter().flat_map(paths).collect()
}

/// The role title of `kind`'s lead.
pub fn lead_title(kind: Kind) -> &'static str {
    match kind {
        Kind::Zone => platform::permission::role::ZONAL_CAMPUS_LEAD,
        Kind::District => platform::permission::role::DISTRICT_CAMPUS_LEAD,
    }
}

/// A downloaded file: its lines without the `\r\n`.
pub fn csv_lines(res: &Res) -> Vec<String> {
    assert_eq!(res.headers["content-encoding"], "gzip");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    text.split_terminator("\r\n").map(str::to_owned).collect()
}

/// The `new_data` of every export `actor` recorded for `route`.
pub async fn exports(pool: &MySqlPool, actor: &str, route: &str) -> Vec<Value> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT entity_name, CAST(new_data AS CHAR) FROM system_action_log
          WHERE action_type = 'USER_EXPORT' AND actor_user_id = ? AND entity_id = ? ORDER BY created_at, id",
    )
    .bind(actor)
    .bind(route)
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(entity, data)| {
            let mut v: Value = serde_json::from_str(&data).unwrap();
            v["entity_name"] = Value::String(entity);
            v
        })
        .collect()
}

/// A test's zones, districts, colleges and people; see the module docs.
pub struct World {
    pub pool: MySqlPool,
    tag: &'static str,
    owner: Fixture,
    people: Vec<Fixture>,
    state: String,
    task: String,
    /// The world's clock, to the second.
    pub now: NaiveDateTime,
    _lock: MutexGuard<'static, ()>,
    _accounts: RwLockReadGuard<'static, ()>,
}

impl World {
    /// A fresh world; `tag` (a few letters) names its ids.
    pub async fn new(pool: &MySqlPool, tag: &'static str) -> Self {
        let accounts = adding_accounts().await;
        let lock = LOCK.lock().await;
        sweep(pool).await;
        let owner = throwaway(pool, "w3zd").await;
        let state: String = sqlx::query_scalar("SELECT id FROM state WHERE name NOT LIKE 'w1-%' ORDER BY id LIMIT 1")
            .fetch_one(pool)
            .await
            .unwrap();
        let task: String = sqlx::query_scalar("SELECT id FROM task_list WHERE created_at < ? ORDER BY id LIMIT 1")
            .bind(run_start())
            .fetch_one(pool)
            .await
            .unwrap();
        let now = Utc::now().naive_utc();
        let now = now - Duration::nanoseconds(i64::from(now.nanosecond()));
        Self { pool: pool.clone(), tag, owner, people: Vec::new(), state, task, now, _lock: lock, _accounts: accounts }
    }

    /// This world's id for `local`.
    pub fn id(&self, local: &str) -> String {
        format!("w3zd-{}-{local}", self.tag)
    }

    /// `days` days before [`Self::now`].
    pub fn ago(&self, days: i64) -> NaiveDateTime {
        self.now - Duration::days(days)
    }

    /// The first second of the current UTC month and of the next.
    pub fn month(&self) -> (NaiveDateTime, NaiveDateTime) {
        platform::time::month_range(self.now)
    }

    /// A zone.
    pub async fn zone(&self, local: &str, name: &str) -> String {
        let id = self.id(local);
        sqlx::query(
            "INSERT INTO zone (id, name, state_id, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(name)
        .bind(&self.state)
        .bind(&self.owner.id)
        .bind(&self.owner.id)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// A district of `zone`.
    pub async fn district(&self, local: &str, name: &str, zone: &str) -> String {
        let id = self.id(local);
        sqlx::query(
            "INSERT INTO district (id, name, zone_id, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(name)
        .bind(zone)
        .bind(&self.owner.id)
        .bind(&self.owner.id)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// An organisation of `org_type`, maybe in a district.
    pub async fn org(&self, local: &str, title: &str, code: &str, org_type: &str, district: Option<&str>) -> String {
        let id = self.id(local);
        sqlx::query(
            "INSERT INTO organization (id, title, code, org_type, district_id, updated_by, updated_at, created_by,
                                       created_at)
             VALUES (?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(title)
        .bind(code)
        .bind(org_type)
        .bind(district)
        .bind(&self.owner.id)
        .bind(&self.owner.id)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// A College in `district`, named after its code.
    pub async fn college(&self, local: &str, code: &str, district: &str) -> String {
        self.org(local, &format!("W3ZD {code}"), code, "College", Some(district)).await
    }

    /// The `college` row of an organisation: its level.
    pub async fn college_level(&self, org: &str, level: i32) {
        sqlx::query(
            "INSERT INTO college (id, level, org_id, updated_by, updated_at, created_by, created_at)
             VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(level)
        .bind(org)
        .bind(&self.owner.id)
        .bind(&self.owner.id)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A throwaway account named `name`.
    pub async fn person(&mut self, name: &str) -> Fixture {
        let f = throwaway(&self.pool, "w3zd").await;
        sqlx::query("UPDATE `user` SET full_name = ? WHERE id = ?")
            .bind(name)
            .bind(&f.id)
            .execute(&self.pool)
            .await
            .unwrap();
        self.people.push(f.clone());
        f
    }

    /// A person with a verified link to `org`, made 30 days ago.
    pub async fn member(&mut self, name: &str, org: &str) -> Fixture {
        let f = self.person(name).await;
        self.link(&f, org, true, self.ago(30)).await;
        f
    }

    /// A link of `user` to `org`.
    pub async fn link(&self, user: &Fixture, org: &str, verified: bool, at: NaiveDateTime) {
        sqlx::query(
            "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
             VALUES (UUID(), ?, ?, ?, ?, ?)",
        )
        .bind(&user.id)
        .bind(org)
        .bind(verified)
        .bind(&self.owner.id)
        .bind(at)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A wallet of `karma`, last updated `updated`, made `created`.
    pub async fn wallet_at(&self, user: &Fixture, karma: i64, updated: NaiveDateTime, created: NaiveDateTime) {
        sqlx::query(
            "INSERT INTO wallet (id, user_id, karma, coin, updated_by, updated_at, created_by, created_at)
             VALUES (UUID(), ?, ?, 0, ?, ?, ?, ?)",
        )
        .bind(&user.id)
        .bind(karma)
        .bind(&self.owner.id)
        .bind(updated)
        .bind(&self.owner.id)
        .bind(created)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A wallet of `karma`.
    pub async fn wallet(&self, user: &Fixture, karma: i64) {
        self.wallet_at(user, karma, self.ago(1), self.ago(100)).await;
    }

    /// Puts `user` at the level of this `order`.
    pub async fn at_level(&self, user: &Fixture, order: i32) {
        sqlx::query(
            "INSERT INTO user_lvl_link (id, user_id, level_id, updated_by, updated_at, created_by, created_at)
             SELECT UUID(), ?, lv.id, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP() FROM level lv WHERE lv.level_order = ?
              ORDER BY lv.id LIMIT 1",
        )
        .bind(&user.id)
        .bind(&self.owner.id)
        .bind(&self.owner.id)
        .bind(order)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A karma log of `user` at `at`.
    pub async fn log(&self, user: &Fixture, approved: bool, at: NaiveDateTime) {
        sqlx::query(
            "INSERT INTO karma_activity_log (id, user_id, karma, task_id, appraiser_approved, updated_by, updated_at,
                                             created_by, created_at)
             VALUES (UUID(), ?, 10, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&user.id)
        .bind(&self.task)
        .bind(approved)
        .bind(&self.owner.id)
        .bind(at)
        .bind(&self.owner.id)
        .bind(at)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A role link of `user` to `title` made at `at`, in `state` (the role is made by the owner when
    /// missing).
    pub async fn role(&self, user: &Fixture, title: &str, state: Link, at: NaiveDateTime) {
        sqlx::query(
            "INSERT INTO role (id, title, updated_by, updated_at, created_by, created_at)
             SELECT CONCAT('w3zd-role-', LEFT(UUID(), 8)), ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP() FROM DUAL
              WHERE NOT EXISTS (SELECT 1 FROM role WHERE title = ?)",
        )
        .bind(title)
        .bind(&self.owner.id)
        .bind(&self.owner.id)
        .bind(title)
        .execute(&self.pool)
        .await
        .unwrap();
        let (verified, active, revoked) = match state {
            Link::Held => (true, true, false),
            Link::Pending => (false, true, false),
            Link::Inactive => (true, false, false),
            Link::Revoked => (true, true, true),
        };
        sqlx::query(
            "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary,
                                         revoked_at, revoked_by)
             SELECT UUID(), ?, r.id, ?, ?, ?, ?, 0, IF(?, UTC_TIMESTAMP(), NULL), IF(?, ?, NULL)
               FROM role r WHERE r.title = ?",
        )
        .bind(&user.id)
        .bind(verified)
        .bind(&self.owner.id)
        .bind(at)
        .bind(active)
        .bind(revoked)
        .bind(revoked)
        .bind(&self.owner.id)
        .bind(title)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A member of `org` holding `kind`'s lead role, and their token.
    pub async fn lead(&mut self, kind: Kind, name: &str, org: &str) -> (Fixture, String) {
        let f = self.member(name, org).await;
        self.role(&f, lead_title(kind), Link::Held, self.ago(5)).await;
        let tok = token(&f);
        (f, tok)
    }

    /// Suspends `user`.
    pub async fn suspend(&self, user: &Fixture) {
        crate::common::suspended(&self.pool, &user.id, true).await;
    }

    /// Removes everything the world wrote.
    pub async fn finish(self) {
        for person in &self.people {
            drop_account(&self.pool, person).await;
        }
        drop_account(&self.pool, &self.owner).await;
    }
}

/// A role link's state.
#[derive(Debug, Clone, Copy)]
pub enum Link {
    Held,
    Pending,
    Inactive,
    Revoked,
}

/// Removes what a failed run left: its accounts (and with them, by the foreign keys, everything they made),
/// then any row named like a world's.
async fn sweep(pool: &MySqlPool) {
    college_world::leftovers(pool).await;
    manage::leftovers(pool).await;
    let left: Vec<(String, String)> =
        sqlx::query_as("SELECT id, muid FROM `user` WHERE muid LIKE 'rs-tmp-w3zd-%'").fetch_all(pool).await.unwrap();
    for (id, muid) in left {
        drop_account(pool, &Fixture { id, muid }).await;
    }
    for table in ["zone", "organization", "role"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE id LIKE 'w3zd-%'")))
            .execute(pool)
            .await
            .unwrap();
    }
}
