//! Rows for the job tests on `mu_test`. A rule test writes them inside the
//! run's transaction and runs the job as a dry run, so the rollback removes
//! them and everything the job changed; the few tests that commit rows
//! remove them with [`wipe_user`]. Every id starts with [`MARK`]. The job
//! tests hold one lock, as several jobs update whole tables.

use std::sync::Arc;

use chrono::{NaiveDate, NaiveDateTime};
use platform::Core;
use platform::time::now_micros;
use sqlx::MySqlConnection;
use tokio::sync::{Mutex, MutexGuard};

use super::sweep::{Mode, Run};
use crate::testing::Env;

/// The start of every id the tests write.
pub const MARK: &str = "wjx-";

static DB: Mutex<()> = Mutex::const_new(());

/// A job test's services, holding the job tests' lock.
pub struct Db {
    pub env: Env,
    _lock: MutexGuard<'static, ()>,
}

/// `None` (skipped) without `MULEARN_RS_TEST_ENV_FILE`.
pub async fn db() -> Option<Db> {
    let lock = DB.lock().await;
    Some(Db { env: Env::new().await?, _lock: lock })
}

impl Db {
    /// A dry run at `now` whose system user is `system`.
    pub async fn run(&self, now: NaiveDateTime, system: Option<&str>) -> Run {
        let mut run = Run::begin(&self.env.core, Mode::DryRun, now).await.unwrap();
        run.core = with_system(&self.env.core, system);
        run
    }

    /// A dry run now.
    pub async fn now(&self) -> Run {
        self.run(now_micros(), None).await
    }
}

/// `core` with `SYSTEM_ADMIN_ID` set to `system`.
pub fn with_system(core: &Core, system: Option<&str>) -> Core {
    let mut settings = (*core.settings).clone();
    settings.system_admin_id = system.map(str::to_owned);
    let mut core = core.clone();
    core.settings = Arc::new(settings);
    core
}

/// A new id under [`MARK`].
pub fn id() -> String {
    format!("{MARK}{}", uuid::Uuid::new_v4().simple())
}

/// A new account named `name`.
pub async fn user(c: &mut MySqlConnection, name: &str) -> String {
    let id = id();
    sqlx::query("INSERT INTO `user` (id, full_name, muid, email, created_at) VALUES (?, ?, ?, ?, UTC_TIMESTAMP())")
        .bind(&id)
        .bind(name)
        .bind(format!("{id}@mulearn"))
        .bind(format!("{id}@wjx.test"))
        .execute(&mut *c)
        .await
        .unwrap();
    id
}

/// Gives `user` a verified, active link to role `title`.
pub async fn hold(c: &mut MySqlConnection, user: &str, title: &str) {
    let done = sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, is_active, created_by, created_at) \
         SELECT ?, ?, r.id, 1, 1, ?, UTC_TIMESTAMP() FROM role r WHERE r.title = ? LIMIT 1",
    )
    .bind(id())
    .bind(user)
    .bind(user)
    .bind(title)
    .execute(&mut *c)
    .await
    .unwrap();
    assert_eq!(done.rows_affected(), 1, "role {title} exists");
}

/// One text column of the row `sql` selects by `id`.
pub async fn text(c: &mut MySqlConnection, sql: &'static str, id: &str) -> Option<String> {
    sqlx::query_scalar(sql).bind(id).fetch_one(&mut *c).await.unwrap()
}

/// One number of the row `sql` selects by `id`.
pub async fn number(c: &mut MySqlConnection, sql: &'static str, id: &str) -> i64 {
    sqlx::query_scalar(sql).bind(id).fetch_one(&mut *c).await.unwrap()
}

/// The (title, description) of `user`'s notifications.
pub async fn notes(c: &mut MySqlConnection, user: &str) -> Vec<(String, String)> {
    sqlx::query_as("SELECT title, description FROM notification WHERE user_id = ? ORDER BY created_at, id")
        .bind(user)
        .fetch_all(&mut *c)
        .await
        .unwrap()
}

/// An intern team.
pub async fn team(c: &mut MySqlConnection, by: &str) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO intern_teams (id, name, code, created_by, created_at, updated_by, updated_at) \
         VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(format!("WJX {}", &id[4..12]))
    .bind(&id[4..14])
    .bind(by)
    .bind(by)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

/// `user`'s current membership of `team`.
pub async fn member(
    c: &mut MySqlConnection,
    team: &str,
    user: &str,
    status: &str,
    previous: Option<&str>,
    (join, end): (NaiveDate, NaiveDate),
) -> String {
    let id = id();
    sqlx::query(
        "INSERT INTO user_intern_team_link (id, user_id, team_id, intern_status, previous_intern_status, join_date, \
         end_date, is_current, created_by, created_at, updated_by, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(user)
    .bind(team)
    .bind(status)
    .bind(previous)
    .bind(join)
    .bind(end)
    .bind(user)
    .bind(user)
    .execute(&mut *c)
    .await
    .unwrap();
    id
}

/// Removes committed account `user` and the rows the tests give it.
pub async fn wipe_user(c: &mut MySqlConnection, user: &str) {
    for sql in [
        "DELETE FROM achievement_audit_log WHERE user_id = ?",
        "DELETE FROM user_achievements_log WHERE user_id = ?",
        "DELETE FROM wallet WHERE user_id = ?",
        "DELETE FROM karma_activity_log WHERE user_id = ?",
        "DELETE FROM notification WHERE user_id = ?",
        "DELETE FROM user_role_link WHERE user_id = ?",
        "DELETE FROM `user` WHERE id = ?",
    ] {
        sqlx::query(sql).bind(user).execute(&mut *c).await.unwrap();
    }
}
