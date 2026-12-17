//! MySQL connection pool.
//!
//! Django opens a new connection per request (`CONN_MAX_AGE = 0`). Here one
//! bounded pool is shared by every request, each connection is set to UTC
//! and utf8mb4 when it opens, and every SELECT gets a server-side deadline
//! (`max_execution_time`) so one slow query cannot hold a connection forever.

use std::time::Duration;

use sqlx::ConnectOptions;
use sqlx::mysql::{MySqlConnectOptions, MySqlPool, MySqlPoolOptions};

use crate::config::Settings;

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
                sqlx::query("SET SESSION max_execution_time = ?").bind(timeout_ms).execute(&mut *conn).await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await?;
    sqlx::query("SELECT 1").execute(&pool).await?;
    Ok(pool)
}
