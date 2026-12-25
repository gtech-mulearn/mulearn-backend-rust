//! Learning circles (`dashboard/learningcircle/`): circles, membership and
//! invites, meetings and attendance, reports and their karma.
//!
//! The people are throwaway accounts (`rs-tmp-lc-…`) with their own
//! organisation, so no pick or campus list meets them. The four LC karma
//! tasks are not in the seed: [`World`] adds the missing ones and removes
//! them after, and every test here holds [`SERIAL`] meanwhile (a hashtag is
//! a unique key). Everything else a test writes goes with its accounts:
//! circles, links, meetings, attendee rows, logs and wallets cascade, and
//! [`World::finish`] removes the notifications and broadcasts.

mod attend;
mod circle;
mod meetings;
mod membership;
mod reports;

use serde_json::{Value, json};
use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard, RwLockReadGuard};

use crate::common::{Fixture, Pending, Res, TestApp, adding_accounts, throwaway, token};
use crate::notify_feed::dispatch::forget;

/// Held by every test here.
pub static SERIAL: Mutex<()> = Mutex::const_new(());

/// The tag of this module's throwaway accounts.
const TAG: &str = "lc";

/// The title of the tasks [`World`] adds.
const TASK_TITLE: &str = "rs-lc-test";

/// The LC tasks: hashtag and karma (Django's `Lc`).
pub const TASKS: [(&str, i64); 4] =
    [("#lc-meet-create", 1), ("#lc-meet-join", 1), ("#lc-attendee-report", 2), ("#lc-meet-report", 5)];

/// The route `rest` under `dashboard/learningcircle/`.
pub fn p(rest: &str) -> String {
    format!("dashboard/learningcircle/{rest}")
}

/// Throwaway people, their organisation, an active interest group and the
/// LC tasks.
pub struct World {
    pub t: TestApp,
    pub u: Vec<Fixture>,
    /// An organisation of user 0's (a verified link).
    pub org: String,
    /// An active interest group.
    pub ig: String,
    _serial: MutexGuard<'static, ()>,
    _accounts: RwLockReadGuard<'static, ()>,
}

impl World {
    /// `n` (at least 1) throwaway users.
    pub async fn start(n: usize) -> Option<Self> {
        let accounts = adding_accounts().await;
        let serial = SERIAL.lock().await;
        let t = Pending::new(&[("FIREBASE_CREDENTIALS", "")]).await?.start().await;
        stale(&t.pool).await;
        let mut u = Vec::new();
        for _ in 0..n {
            u.push(throwaway(&t.pool, TAG).await);
        }
        let ig: String =
            sqlx::query_scalar("SELECT id FROM interest_group WHERE status = 'active' ORDER BY id LIMIT 1")
                .fetch_one(&t.pool)
                .await
                .unwrap();
        let org = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO organization (id, title, code, org_type, updated_by, updated_at, created_by, created_at)
             VALUES (?, 'RS LC Org', ?, 'Community', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&org)
        .bind(format!("rslc{}", &org[..8]))
        .bind(&u[0].id)
        .bind(&u[0].id)
        .execute(&t.pool)
        .await
        .unwrap();
        let w = Self { t, u, org, ig, _serial: serial, _accounts: accounts };
        w.org_link(0, &w.org.clone(), true).await;
        for (hashtag, karma) in TASKS {
            sqlx::query(
                "INSERT IGNORE INTO task_list (id, hashtag, title, karma, type_id, active, variable_karma, updated_by,
                                               updated_at, created_by, created_at, is_deleted)
                 SELECT ?, ?, ?, ?, (SELECT id FROM task_type ORDER BY id LIMIT 1), 0, 0, ?, UTC_TIMESTAMP(), ?,
                        UTC_TIMESTAMP(), 0",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(hashtag)
            .bind(TASK_TITLE)
            .bind(karma)
            .bind(&w.u[0].id)
            .bind(&w.u[0].id)
            .execute(&w.t.pool)
            .await
            .unwrap();
        }
        Some(w)
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.t.pool
    }

    /// User `i`'s token.
    pub fn tok(&self, i: usize) -> String {
        token(&self.u[i])
    }

    /// User `i`'s id.
    pub fn id(&self, i: usize) -> &str {
        &self.u[i].id
    }

    /// A request as user `i` (`None`: anonymous), JSON body.
    pub async fn call(&self, method: &str, rest: &str, user: Option<usize>, body: &Value) -> Res {
        let tok = user.map(|i| self.tok(i));
        if method == "GET" {
            return self.t.get(&p(rest), tok.as_deref()).await;
        }
        self.t.json(method, &p(rest), tok.as_deref(), body).await
    }

    /// A link of user `i` to `org`.
    pub async fn org_link(&self, i: usize, org: &str, verified: bool) {
        sqlx::query(
            "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
             VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP())",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(self.id(i))
        .bind(org)
        .bind(verified)
        .bind(self.id(i))
        .execute(self.pool())
        .await
        .unwrap();
    }

    /// A circle of user `creator` (its lead), written directly.
    pub async fn circle(&self, creator: usize, title: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO learning_circle (id, title, description, ig_id, org_id, updated_at, created_by, created_at)
             VALUES (?, ?, 'A circle', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(title)
        .bind(&self.ig)
        .bind(&self.org)
        .bind(self.id(creator))
        .execute(self.pool())
        .await
        .unwrap();
        self.member(&id, creator, true).await;
        id
    }

    /// An accepted link of user `i` to `circle`.
    pub async fn member(&self, circle: &str, i: usize, lead: bool) -> String {
        self.link(circle, i, lead, Some(true), None).await
    }

    /// A link of user `i` to `circle`: `accepted` `None` is pending. Each
    /// link of a circle is a second after the one before, so orders hold.
    pub async fn link(&self, circle: &str, i: usize, lead: bool, accepted: Option<bool>, by: Option<usize>) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO user_circle_link (id, user_id, circle_id, `lead`, is_invited, accepted, accepted_at, created_at,
                                           invited_by)
             SELECT ?, ?, ?, ?, ?, ?, IF(? = 1, UTC_TIMESTAMP() + INTERVAL COUNT(*) SECOND, NULL),
                    UTC_TIMESTAMP() + INTERVAL COUNT(*) SECOND, ?
             FROM user_circle_link WHERE circle_id = ?",
        )
        .bind(&id)
        .bind(self.id(i))
        .bind(circle)
        .bind(lead)
        .bind(by.is_some())
        .bind(accepted)
        .bind(accepted == Some(true))
        .bind(by.map(|b| self.id(b).to_owned()))
        .bind(circle)
        .execute(self.pool())
        .await
        .unwrap();
        id
    }

    /// A meeting of `circle` by user `creator`, starting `minutes` from now
    /// (code `AB12CD`), with the creator joined, as a create leaves it.
    pub async fn meeting(&self, circle: &str, creator: usize, minutes: i64, hours: i32) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO circle_meeting_log (id, circle_id, meet_code, title, description, mode, is_report_needed,
                 coord_x, coord_y, meet_place, meet_link, meet_time, duration, created_by, created_at, updated_at)
             VALUES (?, ?, 'AB12CD', 'Week 1', 'Intro', 'online', 0, 0, 0, 'Zoom', 'https://meet.test/x',
                     UTC_TIMESTAMP() + INTERVAL ? MINUTE, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(circle)
        .bind(minutes)
        .bind(hours)
        .bind(self.id(creator))
        .execute(self.pool())
        .await
        .unwrap();
        self.attendee(&id, creator, true).await;
        id
    }

    /// An attendee row of user `i`, a second after the meeting's last one.
    pub async fn attendee(&self, meet: &str, i: usize, joined: bool) {
        sqlx::query(
            "INSERT INTO circle_meet_attendees (id, user_id, meet_id, is_joined, joined_at, created_at, updated_at)
             SELECT ?, ?, ?, ?, IF(? = 1, UTC_TIMESTAMP(), NULL), UTC_TIMESTAMP() + INTERVAL COUNT(*) SECOND,
                    UTC_TIMESTAMP()
             FROM circle_meet_attendees WHERE meet_id = ?",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(self.id(i))
        .bind(meet)
        .bind(joined)
        .bind(joined)
        .bind(meet)
        .execute(self.pool())
        .await
        .unwrap();
    }

    /// User `i`'s karma logs of `hashtag`: their count and sum.
    pub async fn karma(&self, i: usize, hashtag: &str) -> (i64, i64) {
        sqlx::query_as(
            "SELECT COUNT(*), CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) FROM karma_activity_log k
             JOIN task_list t ON t.id = k.task_id WHERE k.user_id = ? AND t.hashtag = ?",
        )
        .bind(self.id(i))
        .bind(hashtag)
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    /// User `i`'s wallet karma (0 without one).
    pub async fn wallet(&self, i: usize) -> i64 {
        let k: Option<i64> = sqlx::query_scalar("SELECT CAST(karma AS SIGNED) FROM wallet WHERE user_id = ?")
            .bind(self.id(i))
            .fetch_optional(self.pool())
            .await
            .unwrap();
        k.unwrap_or(0)
    }

    /// User `i`'s notifications: `(type, title, description)`, oldest first.
    pub async fn notes(&self, i: usize) -> Vec<(String, String, String)> {
        sqlx::query_as("SELECT type, title, description FROM notification WHERE user_id = ? ORDER BY created_at, id")
            .bind(self.id(i))
            .fetch_all(self.pool())
            .await
            .unwrap()
    }

    /// One row as `(column…)` of `sql`, bound to `id`.
    pub async fn row<T>(&self, sql: &'static str, id: &str) -> T
    where
        T: for<'r> sqlx::FromRow<'r, sqlx::mysql::MySqlRow> + Send + Unpin,
    {
        sqlx::query_as(sql).bind(id).fetch_one(self.pool()).await.unwrap()
    }

    /// The one column of `sql`'s one row, `?` bound to `id`.
    pub async fn one<T>(&self, sql: &'static str, id: &str) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::MySql> + sqlx::Type<sqlx::MySql> + Send + Unpin,
    {
        sqlx::query_scalar(sql).bind(id).fetch_one(self.pool()).await.unwrap()
    }

    /// Removes the tasks, accounts and everything written for them.
    pub async fn finish(self) {
        remove_tasks(self.pool()).await;
        forget(self.pool(), &self.u).await;
    }
}

/// Removes the tasks this module adds.
async fn remove_tasks(pool: &MySqlPool) {
    let tags: Vec<&str> = TASKS.iter().map(|(h, _)| *h).collect();
    let sql = "DELETE FROM task_list WHERE title = ? AND hashtag IN ({ids})";
    platform::sql::query_in(sql, &[platform::sql::Arg::Str(TASK_TITLE.to_owned())], &tags).execute(pool).await.unwrap();
}

/// Removes what a failed run left.
async fn stale(pool: &MySqlPool) {
    remove_tasks(pool).await;
    let left: Vec<(String, String)> =
        sqlx::query_as("SELECT id, muid FROM `user` WHERE muid LIKE ? AND created_at < ?")
            .bind(format!("rs-tmp-{TAG}-%"))
            .bind(crate::common::run_start())
            .fetch_all(pool)
            .await
            .unwrap();
    let users: Vec<Fixture> = left.into_iter().map(|(id, muid)| Fixture { id, muid }).collect();
    if !users.is_empty() {
        forget(pool, &users).await;
    }
}

/// `{}`.
pub fn empty() -> Value {
    json!({})
}
