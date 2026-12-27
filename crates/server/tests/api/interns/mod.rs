//! Wave 4b interns, part 1 (`crates/interns`): the membership service and
//! the `dashboard/intern/` routes.
//!
//! Every test makes its own accounts and teams ([`Cast`]), named after a
//! fresh mark; members join through the membership service, the way the
//! manage routes will. [`Cast::finish`] removes every intern row of the
//! accounts and teams (ids first, then deletes by key), then the teams,
//! then the accounts. The acting Admin is the seed's.

mod access;
mod board;
mod leave;
mod manage_access;
mod manage_interns;
mod manage_work;
mod membership;
mod minutes;
mod overview;
mod reviews;
mod tasks;
mod team;
mod timesheets;

use chrono::{Duration, NaiveDate, NaiveDateTime};
use interns::membership::{ActorRole, By, Tenure};
use platform::Core;
use sqlx::MySqlPool;
use tokio::sync::RwLockReadGuard;

use crate::common::{Fixture, Pending, TestApp, adding_accounts, admin, drop_account, throwaway, token};

/// The manage routes' prefix under `/api/v1/`.
pub const MI: &str = "dashboard/manage-interns";

/// The intern routes' prefix under `/api/v1/`.
pub const I: &str = "dashboard/intern";

/// The app and a second set of shared dependencies over the same database,
/// caches and fakes, for calling the membership service directly.
pub async fn start() -> Option<(TestApp, Core)> {
    let p = Pending::new(&[]).await?;
    let core = p.core().await;
    Some((p.start().await, core))
}

/// The app on a stopped clock (UTC `now`), for the date windows.
pub async fn start_at(now: NaiveDateTime) -> Option<(TestApp, Core)> {
    let p = Pending::new(&[]).await?;
    let core = p.core().await;
    let app = interns::router(interns::InternsState::at(core.clone(), now))
        .fallback(platform::http::not_found)
        .method_not_allowed_fallback(platform::http::method_not_allowed);
    Some((TestApp { app, pool: p.pool, media: p.media, upstream: p.upstream }, core))
}

/// Today in India.
pub fn today() -> NaiveDate {
    platform::time::ist_date(chrono::Utc::now().naive_utc())
}

/// One test's accounts and teams.
pub struct Cast {
    pub users: Vec<Fixture>,
    pub tokens: Vec<String>,
    pub teams: Vec<String>,
    pub admin: Fixture,
    pub mark: String,
    _accounts: RwLockReadGuard<'static, ()>,
}

impl Cast {
    /// `n` fresh accounts named `<mark> <i>` (takes `adding_accounts`).
    pub async fn new(pool: &MySqlPool, tag: &str, n: usize) -> Self {
        let accounts = adding_accounts().await;
        let mark = format!("rs-int-{tag}-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
        let mut users = Vec::new();
        for i in 0..n {
            let u = throwaway(pool, tag).await;
            sqlx::query("UPDATE `user` SET full_name = ? WHERE id = ?")
                .bind(format!("{mark} {i}"))
                .bind(&u.id)
                .execute(pool)
                .await
                .unwrap();
            users.push(u);
        }
        let tokens = users.iter().map(token).collect();
        Self { users, tokens, teams: Vec::new(), admin: admin(pool).await, mark, _accounts: accounts }
    }

    /// The `i`-th account's id.
    pub fn id(&self, i: usize) -> &str {
        &self.users[i].id
    }

    /// The `i`-th account's token.
    pub fn tok(&self, i: usize) -> &str {
        &self.tokens[i]
    }

    /// The `i`-th account's name.
    pub fn name(&self, i: usize) -> String {
        format!("{} {i}", self.mark)
    }

    /// A new team (made by the seed's Admin); its id. Its name is
    /// `<mark> T<k>`.
    pub async fn team(&mut self, pool: &MySqlPool, active: bool) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let name = format!("{} T{}", self.mark, self.teams.len());
        let code = format!("Z{}", &uuid::Uuid::new_v4().simple().to_string()[..9]).to_uppercase();
        sqlx::query(
            "INSERT INTO intern_teams (id, name, code, is_active, created_by, created_at, updated_by, updated_at)
             VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(&name)
        .bind(&code)
        .bind(active)
        .bind(&self.admin.id)
        .bind(&self.admin.id)
        .execute(pool)
        .await
        .unwrap();
        self.teams.push(id.clone());
        id
    }

    /// The name of team `k`.
    pub fn team_name(&self, k: usize) -> String {
        format!("{} T{k}", self.mark)
    }

    /// The service's actor: the seed's Admin, now.
    pub fn by(&self) -> By<'_> {
        By { actor: &self.admin.id, role: ActorRole::Admin, now: chrono::Utc::now().naive_utc() }
    }

    /// Onboards account `i` into `team` (as a Lead with `lead`), in tenure
    /// from ten days ago to sixty days ahead, and syncs.
    pub async fn join(&self, pool: &MySqlPool, core: &Core, i: usize, team: &str, lead: bool) {
        let tenure = Tenure { join_date: today() - Duration::days(10), end_date: today() + Duration::days(60) };
        self.join_for(pool, core, i, team, lead, tenure).await;
    }

    /// [`Self::join`] with this tenure.
    pub async fn join_for(&self, pool: &MySqlPool, core: &Core, i: usize, team: &str, lead: bool, tenure: Tenure) {
        let mut tx = pool.begin().await.unwrap();
        let (_, changed) =
            interns::membership::onboard(&mut tx, &self.by(), self.id(i), team, tenure, lead).await.unwrap();
        tx.commit().await.unwrap();
        changed.sync(core).await;
    }

    /// Sets account `i`'s current membership status.
    pub async fn status(&self, pool: &MySqlPool, i: usize, status: &str) {
        sqlx::query("UPDATE user_intern_team_link SET intern_status = ? WHERE user_id = ? AND is_current = 1")
            .bind(status)
            .bind(self.id(i))
            .execute(pool)
            .await
            .unwrap();
    }

    /// Removes every intern row of the accounts and teams, the teams, then
    /// the accounts.
    pub async fn finish(self, pool: &MySqlPool) {
        let users: Vec<&str> = self.users.iter().map(|u| u.id.as_str()).collect();
        let teams: Vec<&str> = self.teams.iter().map(String::as_str).collect();
        let names: Vec<String> = (0..self.teams.len()).map(|k| self.team_name(k)).collect();
        let by_user = [
            ("intern_karma_activity_log", "user_id"),
            ("intern_karma_activity_log", "created_by"),
            ("intern_daily_timesheet", "user_id"),
            ("intern_monthly_review", "user_id"),
            ("intern_leave_request", "user_id"),
            ("intern_task", "assigned_to"),
            ("intern_task", "created_by"),
            ("intern_guild_minute", "created_by"),
            ("intern_history", "user_id"),
            ("intern_history", "action_by"),
            ("user_intern_team_link", "user_id"),
        ];
        let by_team = [
            ("intern_karma_activity_log", "team_id"),
            ("intern_daily_timesheet", "team_id"),
            ("intern_monthly_review", "team_id"),
            ("intern_leave_request", "team_id"),
            ("intern_task", "team_id"),
            ("intern_history", "team_id"),
            ("intern_history", "from_team_id"),
            ("user_intern_team_link", "team_id"),
        ];
        for (table, column) in by_user {
            delete_where(pool, table, column, &users).await;
        }
        for (table, column) in by_team {
            delete_where(pool, table, column, &teams).await;
        }
        delete_where(pool, "intern_guild_minute", "guild", &names).await;
        delete_where(pool, "intern_teams", "id", &teams).await;
        for u in &self.users {
            drop_account(pool, u).await;
        }
    }
}

/// Deletes the `table` rows whose `column` is one of `ids`, by primary key
/// and again after a deadlock: parallel cleanups lock neighbouring ranges.
pub async fn delete_where(pool: &MySqlPool, table: &str, column: &str, ids: &[impl AsRef<str>]) {
    let select = format!("SELECT id FROM {table} WHERE {column} IN ({{ids}})");
    let keys: Vec<(String,)> = platform::sql::fetch_in(pool, &select, &[], ids).await.unwrap();
    let keys: Vec<String> = keys.into_iter().map(|(k,)| k).collect();
    if keys.is_empty() {
        return;
    }
    let delete = format!("DELETE FROM {table} WHERE id IN ({{ids}})");
    for attempt in 1.. {
        match platform::sql::query_in(&delete, &[], &keys).execute(pool).await {
            Ok(_) => return,
            Err(e)
                if attempt < 5
                    && e.as_database_error().and_then(sqlx::error::DatabaseError::code).as_deref() == Some("40001") =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(50 * attempt)).await;
            }
            Err(e) => panic!("{delete}: {e}"),
        }
    }
}

/// A task assigned to account `i` in `team`, with this status; its id.
pub async fn task(pool: &MySqlPool, cast: &Cast, i: usize, team: Option<&str>, status: &str, verified: bool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO intern_task (id, title, description, assigned_to, team_id, category, status, complexity, deadline,
                                  iso_week, created_by, created_at, updated_by, updated_at, karma_awarded, is_verified)
         VALUES (?, ?, 'Do it', ?, ?, 'DEV', ?, 'LOW', ?, 1, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP(), 0, ?)",
    )
    .bind(&id)
    .bind(format!("{} task {}", cast.mark, &id[..4]))
    .bind(cast.id(i))
    .bind(team)
    .bind(status)
    .bind(today() + Duration::days(3))
    .bind(&cast.admin.id)
    .bind(&cast.admin.id)
    .bind(verified)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A karma row of `karma` for account `i` (for `task`, if any), dated two
/// years back: the monthly student boards read this table too, and must not
/// see the tests' amounts.
pub async fn karma(pool: &MySqlPool, cast: &Cast, i: usize, karma: i32, task: Option<&str>) {
    sqlx::query(
        "INSERT INTO intern_karma_activity_log (id, user_id, karma, task_id, hashtag, source, created_by, created_at,
                                                updated_by, updated_at)
         VALUES (UUID(), ?, ?, ?, '#intern-test', 'TASK_VERIFIED', ?, UTC_TIMESTAMP() - INTERVAL 800 DAY, ?,
                 UTC_TIMESTAMP())",
    )
    .bind(cast.id(i))
    .bind(karma)
    .bind(task)
    .bind(&cast.admin.id)
    .bind(&cast.admin.id)
    .execute(pool)
    .await
    .unwrap();
}

/// A current membership of `user` in the first seeded team; its id. Teams
/// the tests make are named `rs-…` and are skipped: a membership in one of
/// them would stop that test's [`Cast::finish`] from deleting its team.
pub async fn seeded_membership(pool: &MySqlPool, user: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_intern_team_link (id, user_id, team_id, intern_status, is_current, join_date, end_date,
                                            created_by, created_at, updated_by, updated_at)
         SELECT ?, ?, id, 'ACTIVE', 1, CURDATE() - INTERVAL 10 DAY, CURDATE() + INTERVAL 30 DAY, ?, UTC_TIMESTAMP(), ?,
                UTC_TIMESTAMP() FROM intern_teams WHERE name NOT LIKE 'rs-%' ORDER BY id LIMIT 1",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    id
}
