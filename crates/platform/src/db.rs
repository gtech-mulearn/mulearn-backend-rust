//! MySQL connection pool.
//!
//! Django opens a new connection per request (`CONN_MAX_AGE = 0`). Here one
//! bounded pool is shared by every request, each connection is set to UTC
//! and utf8mb4 when it opens, and every SELECT gets a server-side deadline
//! (`max_execution_time`) so one slow query cannot hold a connection forever.
//!
//! TLS is used when the server offers it (sqlx's `Preferred`, the same as
//! mysqlclient's default under Django). MySQL 8's `caching_sha2_password`
//! needs TLS (or RSA) for a full login, which every login is right after a
//! server restart or `FLUSH PRIVILEGES`: without TLS the service could not
//! start until some other client had logged in as the same user.
//!
//! Transactions run at READ COMMITTED, as Django's do ([ADR 0034](../../../docs/adr/0034-read-committed-like-django.md)):
//! the server default, REPEATABLE READ, takes gap locks on index ranges, and
//! two users' writes deadlocked on them.
//!
//! A connection handed back to the pool must drain and answer a ping within
//! [`RELEASE_DEADLINE`] ([`answered_within`]), or it is closed. sqlx's own
//! check on release has no deadline: a request cancelled in the middle of a
//! query (the client hung up, the request timed out) could leave a
//! connection whose check never ended. Its slot was lost for good, and
//! shutdown waited for it forever (the load test of 2026-12-27).

use std::future::Future;
use std::time::Duration;

use sqlx::mysql::{MySqlConnectOptions, MySqlPool, MySqlPoolOptions};
use sqlx::{ConnectOptions, Connection as _};

use crate::config::Settings;

/// The isolation level of every connection: Django's default for MySQL.
pub const ISOLATION: &str = "READ-COMMITTED";

/// How long a connection handed back to the pool may take to drain what a
/// cancelled request left on it and answer a ping. A connection that a
/// request finished with answers in well under a millisecond; one still
/// streaming a large result is closed rather than drained.
pub const RELEASE_DEADLINE: Duration = Duration::from_secs(2);

/// `Ok(true)` when `check` succeeds within `deadline`; its error when it
/// fails; a time-out error when it takes longer. Run on every connection
/// handed back to the pool ([`connect`]): on an error sqlx closes the
/// connection, frees its slot and logs the error, so a connection left
/// broken by a cancelled request cannot hold a slot forever. Each time-out
/// is counted in `mulearn_db_release_timeouts_total`.
///
/// # Errors
/// `check` fails, or does not finish within `deadline`.
///
/// ```
/// # tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
/// use std::time::Duration;
/// use platform::db::answered_within;
/// let short = Duration::from_millis(10);
/// assert!(answered_within(short, async { Ok(()) }).await.unwrap());
/// assert!(answered_within(short, std::future::pending()).await.is_err());
/// # });
/// ```
pub async fn answered_within(deadline: Duration, check: impl Future<Output = sqlx::Result<()>>) -> sqlx::Result<bool> {
    match tokio::time::timeout(deadline, check).await {
        Ok(Ok(())) => Ok(true),
        Ok(Err(err)) => Err(err),
        Err(_) => {
            metrics::counter!("mulearn_db_release_timeouts_total").increment(1);
            Err(sqlx::Error::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("a released connection did not answer within {deadline:?}; closed"),
            )))
        }
    }
}

/// Opens the pool and checks one connection.
pub async fn connect(settings: &Settings) -> anyhow::Result<MySqlPool> {
    let options = MySqlConnectOptions::new()
        .host(&settings.db_host)
        .port(settings.db_port)
        .username(&settings.db_user)
        .password(settings.db_password.expose())
        .database(&settings.db_name)
        .charset("utf8mb4")
        .collation("utf8mb4_0900_ai_ci")
        .timezone(Some(String::from("+00:00")))
        .statement_cache_capacity(256)
        .log_slow_statements(log::LevelFilter::Warn, Duration::from_millis(500));
    let timeout_ms = settings.db_statement_timeout_ms;
    let pool = MySqlPoolOptions::new()
        .max_connections(settings.db_max_connections)
        .min_connections(2)
        .acquire_timeout(Duration::from_secs(5))
        .idle_timeout(Duration::from_mins(5))
        .max_lifetime(Duration::from_mins(30))
        .after_connect(move |conn, _meta| {
            Box::pin(async move {
                sqlx::query("SET SESSION max_execution_time = ?, SESSION transaction_isolation = ?")
                    .bind(timeout_ms)
                    .bind(ISOLATION)
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            })
        })
        .after_release(|conn, _meta| Box::pin(answered_within(RELEASE_DEADLINE, conn.ping())))
        .connect_with(options)
        .await?;
    sqlx::query("SELECT 1").execute(&pool).await?;
    Ok(pool)
}

/// The user's full name; `None` when there is no such user. Notes and
/// answers that name the caller read it here.
///
/// # Errors
/// The query fails.
pub async fn full_name<'c, E>(exec: E, user_id: &str) -> sqlx::Result<Option<String>>
where
    E: sqlx::Executor<'c, Database = sqlx::MySql>,
{
    sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?").bind(user_id).fetch_optional(exec).await
}

/// The text of [`ACTIVE`], for SQL that is a literal or a `const`
/// (`concat!("… AND ", platform::active_user!())`).
///
/// Both columns are NULL. It is spelled as one `COALESCE` so MySQL cannot
/// answer it from the `suspended_by` index: nearly every account has a NULL
/// there, so a scan of active users through that index looks up every row
/// one by one (the active count of mu_bench's 50,000 users: 102 ms through
/// the index, 15 ms as a scan). Lookups by id are unchanged.
///
/// ```
/// assert_eq!(platform::active_user!(), "COALESCE(u.suspended_at, u.suspended_by) IS NULL");
/// ```
#[macro_export]
macro_rules! active_user {
    () => {
        "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
    };
}

/// Accounts Django's default manager returns: neither suspended nor erased
/// (`u` is `user`). The one definition every query for active accounts
/// uses, as `{ACTIVE}` or [`active_user!`].
pub const ACTIVE: &str = crate::active_user!();

/// Whether `user_id` names an active account ([`ACTIVE`]).
///
/// # Errors
/// The query fails.
pub async fn is_active<'c, E>(exec: E, user_id: &str) -> sqlx::Result<bool>
where
    E: sqlx::Executor<'c, Database = sqlx::MySql>,
{
    let found: Option<i32> =
        sqlx::query_scalar(concat!("SELECT 1 FROM `user` u WHERE u.id = ? AND ", crate::active_user!()))
            .bind(user_id)
            .fetch_optional(exec)
            .await?;
    Ok(found.is_some())
}

/// The refusal of a write whose account is suspended or erased by the time
/// it holds the user's row ([`Locked::Gone`]).
pub const NO_USER: &str = "User not found";

/// What [`lock_user`] found. It must be read: a write for a suspended or
/// erased account is refused, or kept on purpose with the reason beside it.
#[must_use = "a suspended or erased account must be refused"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locked {
    /// The user exists and is active.
    Active,
    /// No such user, or one suspended or erased (its row is locked all the same).
    Gone,
}

impl Locked {
    /// Whether the user is active.
    ///
    /// ```
    /// use platform::db::Locked;
    /// assert!(Locked::Active.is_active() && !Locked::Gone.is_active());
    /// ```
    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }
}

/// Locks the user's row until `tx` ends; [`Locked::Gone`] when there is no
/// such user or the user is suspended (Django's `User.objects` hides them).
///
/// Every write by a user takes this lock first, so two writes by one user
/// queue instead of deadlocking on the link tables they both rewrite (a
/// double-clicked save gave MySQL error 1213 and a 500 under load).
pub async fn lock_user(tx: &mut sqlx::Transaction<'_, sqlx::MySql>, user_id: &str) -> sqlx::Result<Locked> {
    let active: Option<bool> =
        sqlx::query_scalar(concat!("SELECT (", crate::active_user!(), ") FROM `user` u WHERE u.id = ? FOR UPDATE"))
            .bind(user_id)
            .fetch_optional(&mut **tx)
            .await?;
    Ok(if active == Some(true) { Locked::Active } else { Locked::Gone })
}

/// The most ids one locking read of [`lock_users`] names. A longer `IN`
/// list over a small table made MySQL scan, and lock, the whole primary key
/// instead of the listed rows, and unrelated writes deadlocked on it.
pub const LOCK_CHUNK: usize = 100;

/// `ids` as [`lock_users`] locks them: each once (case aside), in id order,
/// [`LOCK_CHUNK`] at a time.
///
/// ```
/// use platform::db::lock_chunks;
/// assert_eq!(lock_chunks(&["b", "A", "a", "c"]), [vec!["A", "b", "c"]]);
/// let many: Vec<String> = (0..250).rev().map(|i| format!("{i:03}")).collect();
/// let chunks = lock_chunks(&many);
/// assert_eq!(chunks.iter().map(Vec::len).collect::<Vec<_>>(), [100, 100, 50]);
/// assert_eq!((chunks[0][0], chunks[1][0], chunks[2][49]), ("000", "100", "249"));
/// assert!(lock_chunks::<&str>(&[]).is_empty());
/// ```
pub fn lock_chunks<S: AsRef<str>>(ids: &[S]) -> Vec<Vec<&str>> {
    let mut sorted: Vec<&str> = ids.iter().map(AsRef::as_ref).collect();
    sorted.sort_by_cached_key(|id| id.to_lowercase());
    sorted.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    sorted.chunks(LOCK_CHUNK).map(<[&str]>::to_vec).collect()
}

/// Locks the rows of the users `ids` until `tx` ends ([`lock_user`] for a
/// write that links many people), in id order, so that two writes naming the
/// same people queue instead of deadlocking. Each read names at most
/// [`LOCK_CHUNK`] ids ([`lock_chunks`]). Missing ids lock nothing; the
/// caller reads the users' state after this, under the locks.
///
/// # Errors
/// The query fails.
pub async fn lock_users(tx: &mut sqlx::Transaction<'_, sqlx::MySql>, ids: &[impl AsRef<str>]) -> sqlx::Result<()> {
    let sql = "SELECT id FROM `user` WHERE id IN ({ids}) ORDER BY id FOR UPDATE";
    for chunk in lock_chunks(ids) {
        crate::sql::fetch_in::<(String,), _>(&mut **tx, sql, &[], &chunk).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(20);

    #[tokio::test]
    async fn a_check_that_answers_keeps_the_connection() {
        assert!(answered_within(SHORT, async { Ok(()) }).await.unwrap());
    }

    #[tokio::test]
    async fn a_failed_check_passes_its_error_on() {
        let err = answered_within(SHORT, async { Err(sqlx::Error::PoolClosed) }).await.unwrap_err();
        assert!(matches!(err, sqlx::Error::PoolClosed), "{err:?}");
    }

    #[tokio::test]
    async fn a_check_that_never_answers_times_out_instead_of_hanging() {
        let started = std::time::Instant::now();
        let err = answered_within(SHORT, std::future::pending()).await.unwrap_err();
        assert!(matches!(&err, sqlx::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut), "{err:?}");
        assert!(started.elapsed() < Duration::from_secs(1), "gave up at the deadline");
    }
}
