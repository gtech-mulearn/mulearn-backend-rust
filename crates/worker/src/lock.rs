//! MySQL named locks (`GET_LOCK`) held on a connection of their own.
//!
//! The scheduler's leader holds one for as long as it leads; an exclusive
//! job holds one for the length of a run (W5-CEL-12). A named lock belongs
//! to the connection that took it: only its holder can release it, and
//! MySQL releases it when that connection ends, so a crashed holder never
//! leaves it taken. That is why the connection is taken out of the pool
//! ([`sqlx::pool::PoolConnection::detach`]) and closed after use: a pooled
//! connection would carry the lock into some other request.

use std::fmt::Write as _;

use sha2::{Digest, Sha256};
use sqlx::{Connection, MySqlConnection, MySqlPool};

/// The scheduler's leader lock.
pub const SCHEDULER: &str = "mulearn-worker-scheduler";

/// A lock this process holds.
#[derive(Debug)]
pub struct Held {
    conn: MySqlConnection,
    name: String,
}

/// Takes `name` without waiting; `None` when another connection holds it.
pub async fn try_lock(pool: &MySqlPool, name: &str) -> sqlx::Result<Option<Held>> {
    let mut conn = pool.acquire().await?.detach();
    let got: Option<i64> = sqlx::query_scalar("SELECT GET_LOCK(?, 0)").bind(name).fetch_one(&mut conn).await?;
    if got == Some(1) {
        return Ok(Some(Held { conn, name: name.to_owned() }));
    }
    let _ = conn.close().await;
    Ok(None)
}

impl Held {
    /// Whether the lock is still this connection's (false when the
    /// connection broke, which also released it).
    pub async fn is_held(&mut self) -> bool {
        let mine: sqlx::Result<Option<i64>> = sqlx::query_scalar("SELECT IS_USED_LOCK(?) = CONNECTION_ID()")
            .bind(&self.name)
            .fetch_one(&mut self.conn)
            .await;
        matches!(mine, Ok(Some(1)))
    }

    /// Releases the lock and closes its connection.
    pub async fn release(mut self) {
        let _ = sqlx::query("SELECT RELEASE_LOCK(?)").bind(&self.name).execute(&mut self.conn).await;
        let _ = self.conn.close().await;
    }
}

/// The lock name of an exclusive job: names are capped at 64 characters,
/// task names are longer, so the name is a digest of the task name.
///
/// ```
/// let name = worker::lock::job_lock("mu_celery.learning_circle_aggregates_cron.refresh_learning_circle_aggregates");
/// assert!(name.starts_with("mulearn-worker:") && name.len() == 55);
/// assert_ne!(name, worker::lock::job_lock("mu_celery.org_aggregates_cron.refresh_org_aggregates"));
/// ```
pub fn job_lock(task: &str) -> String {
    let mut name = String::from("mulearn-worker:");
    for byte in Sha256::digest(task.as_bytes()).iter().take(20) {
        let _ = write!(name, "{byte:02x}");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_holder_at_a_time_and_release_frees_it() {
        let Some(env) = crate::testing::Env::new().await else { return };
        let name = format!("{}-lock", env.prefix);
        let pool = &env.core.pool;
        let mut first = try_lock(pool, &name).await.unwrap().expect("free");
        assert!(first.is_held().await);
        assert!(try_lock(pool, &name).await.unwrap().is_none(), "held elsewhere");
        first.release().await;
        let second = try_lock(pool, &name).await.unwrap().expect("released");
        drop(second);
        // A dropped connection ends, and MySQL frees its locks.
        let mut freed = None;
        for _ in 0..50 {
            freed = try_lock(pool, &name).await.unwrap();
            if freed.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        freed.expect("freed with its connection").release().await;
        env.cleanup().await;
    }

    #[tokio::test]
    async fn a_lock_held_by_a_broken_connection_is_not_held() {
        let Some(env) = crate::testing::Env::new().await else { return };
        let name = format!("{}-lock", env.prefix);
        let mut held = try_lock(&env.core.pool, &name).await.unwrap().expect("free");
        let id: u64 = sqlx::query_scalar("SELECT CONNECTION_ID()").fetch_one(&mut held.conn).await.unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("KILL {id}"))).execute(&env.core.pool).await.unwrap();
        assert!(!held.is_held().await);
        env.cleanup().await;
    }
}
