//! User routes (`dashboard/user/*`): the caller's own data, the directory,
//! admin user management and verification.
//!
//! Writes go to users with no role and no organisation link ([`BARE`]),
//! each test at its own offset; every test removes what it added. The tests
//! hold [`LOCK`]: a link one test adds takes its user out of the bare set and
//! would shift another test's pick.

mod admin_cache;
mod admin_erase;
mod admin_read;
mod admin_write;
mod me;
mod org_links;
mod org_verify;
mod plans;
mod reset;
mod search;
mod verification;

use sqlx::MySqlPool;
use tokio::sync::{Mutex, MutexGuard};

use crate::common::{Fixture, SEEDED, run_start};

static LOCK: Mutex<()> = Mutex::const_new(());

/// Holds the module's lock for the rest of a test.
pub async fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().await
}

/// The routes' prefix (under `/api/v1/`).
pub const U: &str = "dashboard/user";

/// Active users with no role link and no organisation link (on `user u`).
pub const BARE: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = u.id)
    AND NOT EXISTS (SELECT 1 FROM user_role_link r WHERE r.user_id = u.id)";

/// `N` bare users from the `offset`-th, counted from the end so other
/// suites' picks (from the start) never meet these. One query reads them
/// all, so they are distinct even while other suites change who is bare.
pub async fn bares<const N: usize>(pool: &MySqlPool, offset: u32) -> [Fixture; N] {
    let sql = format!(
        "SELECT u.id, u.muid FROM `user` u WHERE ({BARE}) AND {SEEDED} ORDER BY u.id DESC LIMIT {N} OFFSET {offset}"
    );
    let rows: Vec<(String, String)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(run_start()).fetch_all(pool).await.unwrap();
    let users: Vec<Fixture> = rows.into_iter().map(|(id, muid)| Fixture { id, muid }).collect();
    users.try_into().unwrap_or_else(|v: Vec<Fixture>| panic!("{} bare users at {offset}, not {N}", v.len()))
}

/// The `offset`-th bare user, counted from the end (see [`bares`]).
pub async fn bare(pool: &MySqlPool, offset: u32) -> Fixture {
    let [user] = bares(pool, offset).await;
    user
}

/// Removes every organisation and role link of `user` (a bare user).
pub async fn strip(pool: &MySqlPool, user: &Fixture) {
    for table in ["user_organization_link", "user_role_link"] {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE user_id = ?")))
            .bind(&user.id)
            .execute(pool)
            .await
            .unwrap();
    }
}
