//! Voucher codes: `P<ddmmyy><serial>`, the UTC date of issue and a serial
//! of at least four digits (`utils/karma_voucher.py:generate_ordered_id`).
//!
//! W5-KV-2: every write that issues or moves vouchers holds the MySQL lock
//! [`LOCK`] on its own connection around its transaction, and a new serial
//! is one past the day's highest: the highest live code, and the highest
//! code an audit row names (a deleted voucher's audit row keeps its
//! code). `voucher_log.code` is `UNIQUE` (alter 2.08).

use platform::envelope::ApiError;
use sqlx::pool::PoolConnection;
use sqlx::{MySql, MySqlConnection, MySqlPool};

/// The named lock every voucher write holds.
pub const LOCK: &str = "voucher_code";

/// Seconds a write waits for [`LOCK`].
pub const WAIT_SECS: u32 = 10;

/// `P<ddmmyy>`: the prefix of every code issued on `day`.
///
/// ```
/// let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
/// assert_eq!(vouchers::code::prefix(day), "P051226");
/// ```
#[must_use]
pub fn prefix(day: chrono::NaiveDate) -> String {
    format!("P{}", day.format("%d%m%y"))
}

/// The code of `serial` under `prefix`, zero-padded to four digits.
///
/// ```
/// use vouchers::code::code;
/// assert_eq!(code("P051226", 7), "P0512260007");
/// assert_eq!(code("P051226", 12345), "P05122612345");
/// ```
#[must_use]
pub fn code(prefix: &str, serial: u64) -> String {
    format!("{prefix}{serial:04}")
}

/// The highest serial issued under `prefix`: live codes and the codes audit
/// rows of vouchers name. A code with no number after the prefix counts 0.
const HIGHEST: &str = "SELECT CAST(GREATEST(
    COALESCE((SELECT MAX(CAST(SUBSTRING(code, 8) AS UNSIGNED)) FROM voucher_log WHERE code LIKE ?), 0),
    COALESCE((SELECT MAX(CAST(SUBSTRING(entity_id, 8) AS UNSIGNED)) FROM system_action_log
        WHERE entity_name = 'voucher_log' AND entity_id LIKE ?), 0)) AS UNSIGNED)";

/// The next `n` codes under `prefix`, after the highest issued. Call it
/// only while holding [`Lock`].
///
/// # Errors
/// A database error.
pub async fn next(conn: &mut MySqlConnection, prefix: &str, n: usize) -> sqlx::Result<Vec<String>> {
    let pattern = format!("{prefix}%");
    let highest: u64 = sqlx::query_scalar(HIGHEST).bind(&pattern).bind(&pattern).fetch_one(conn).await?;
    Ok((1..=n as u64).map(|i| code(prefix, highest + i)).collect())
}

/// [`LOCK`], held by one pooled connection. Run the write's transaction on
/// [`Lock::conn`], then [`Lock::release`]. Dropped without a release (an
/// error, or the request cancelled) the connection is closed instead of
/// returned, which frees the lock on the server.
pub struct Lock {
    conn: PoolConnection<MySql>,
    released: bool,
}

impl std::fmt::Debug for Lock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lock").field("released", &self.released).finish_non_exhaustive()
    }
}

impl Lock {
    /// Takes [`LOCK`], waiting up to [`WAIT_SECS`].
    ///
    /// # Errors
    /// A database error, or 503 when the lock stays busy.
    pub async fn take(pool: &MySqlPool) -> Result<Self, ApiError> {
        let mut conn = pool.acquire().await?;
        let got: Option<i64> =
            sqlx::query_scalar("SELECT GET_LOCK(?, ?)").bind(LOCK).bind(WAIT_SECS).fetch_one(&mut *conn).await?;
        if got == Some(1) {
            Ok(Self { conn, released: false })
        } else {
            tracing::warn!(lock = LOCK, "voucher code lock busy");
            Err(ApiError::Unavailable("Vouchers are being issued; try again.".into()))
        }
    }

    /// The connection holding the lock.
    pub fn conn(&mut self) -> &mut MySqlConnection {
        &mut self.conn
    }

    /// Releases the lock; the connection goes back to the pool.
    ///
    /// # Errors
    /// A database error (the connection is then closed).
    pub async fn release(mut self) -> sqlx::Result<()> {
        sqlx::query("DO RELEASE_LOCK(?)").bind(LOCK).execute(&mut *self.conn).await?;
        self.released = true;
        Ok(())
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if !self.released {
            self.conn.close_on_drop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_serial_follows_the_seven_character_prefix() {
        let day = chrono::NaiveDate::from_ymd_opt(2025, 1, 31).unwrap();
        let p = prefix(day);
        assert_eq!(p.chars().count(), 7, "SUBSTRING(code, 8) starts at the serial");
        assert_eq!(code(&p, 1), "P3101250001");
        assert!(HIGHEST.matches("LIKE ?").count() == 2 && HIGHEST.contains("entity_name = 'voucher_log'"));
    }
}
