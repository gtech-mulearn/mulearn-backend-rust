//! `GET push/admin/stats/?days=N`: push deliveries of the last `N` days
//! (1..90, default 14) by source, kind and status, the copy variants'
//! open rates, and the active device count.
//!
//! Changes from Django:
//! - A `days` that is not a whole number is a 400; Django answered 500
//!   (W2-NTF-10).
//! - Each answer is kept for [`TTL`], per `days`: every dashboard visit
//!   scanned up to 90 days of delivery rows (W2-NTF-16).

use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use bytes::Bytes;
use chrono::Duration as Span;
use moka::future::Cache;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, success_bytes};
use platform::memo;
use platform::pagination::query_last;
use platform::py;
use platform::time::now_micros;
use serde_json::json;
use sqlx::MySqlPool;

use crate::NotifyState;
use crate::team::require;

/// How long one answer is kept.
pub const TTL: Duration = Duration::from_mins(1);
/// The default window and its bounds, in days.
const DAYS: (i64, i64, i64) = (14, 1, 90);

/// A failed build: the database or serialization.
type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The answers kept per `days`.
pub type StatsCache = Cache<i64, Bytes>;

/// A new, empty cache: at most one answer per possible `days`.
pub fn cache() -> StatsCache {
    Cache::builder().max_capacity(90).time_to_live(TTL).build()
}

/// `days`: its last value, `int()` as Python, clamped; absent or empty
/// means the default.
///
/// # Errors
/// A value that is not a whole number.
pub fn days(raw: Option<&str>) -> Result<i64, ApiError> {
    let Some(text) = query_last(raw, "days").filter(|v| !v.is_empty()) else { return Ok(DAYS.0) };
    let n = py::int(&text).ok_or_else(|| ApiError::bad("days must be a whole number."))?;
    Ok(i64::try_from(n.clamp(i128::from(DAYS.1), i128::from(DAYS.2))).unwrap_or(DAYS.0))
}

#[derive(sqlx::FromRow)]
struct Group {
    source: String,
    kind: String,
    status: String,
    n: i64,
    opened: i64,
}

#[derive(sqlx::FromRow)]
struct VariantStat {
    variant: String,
    sent: i64,
    opened: i64,
}

/// The three aggregates, as envelope bytes.
async fn build(pool: MySqlPool, days: i64) -> Result<Bytes, BoxError> {
    let since = now_micros() - Span::days(days);
    let groups: Vec<Group> = sqlx::query_as(
        "SELECT source, kind, status, COUNT(id) AS n, COUNT(CASE WHEN opened_at IS NOT NULL THEN id END) AS opened \
         FROM push_delivery_log WHERE created_at >= ? GROUP BY source, kind, status ORDER BY source, kind, status",
    )
    .bind(since)
    .fetch_all(&pool)
    .await?;
    let variants: Vec<VariantStat> = sqlx::query_as(
        "SELECT variant, COUNT(id) AS sent, COUNT(CASE WHEN opened_at IS NOT NULL THEN id END) AS opened \
         FROM push_delivery_log WHERE created_at >= ? AND status = 'sent' AND variant IS NOT NULL \
         GROUP BY variant ORDER BY variant",
    )
    .bind(since)
    .fetch_all(&pool)
    .await?;
    let (devices, users): (i64, i64) =
        sqlx::query_as("SELECT COUNT(id), COUNT(DISTINCT user_id) FROM user_push_device WHERE is_active = 1")
            .fetch_one(&pool)
            .await?;
    let rows: Vec<_> = groups
        .iter()
        .map(|g| json!({"source": g.source, "kind": g.kind, "status": g.status, "n": g.n, "opened": g.opened}))
        .collect();
    let variants: Vec<_> =
        variants.iter().map(|v| json!({"variant": v.variant, "sent": v.sent, "opened": v.opened})).collect();
    let body =
        json!({"days": days, "devices": {"devices": devices, "users": users}, "rows": rows, "variants": variants});
    Ok(success_bytes(&body)?)
}

/// `GET push/admin/stats/`.
///
/// # Errors
/// No access, a bad `days`, or the database fails.
pub async fn stats(State(st): State<NotifyState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    require(&st.core, &user).await?;
    let days = days(raw.as_deref())?;
    memo::envelope(&st.push_stats, days, "push stats", build(st.core.pool.clone(), days)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_read_as_django() {
        assert_eq!(days(None).unwrap(), 14);
        assert_eq!(days(Some("days=")).unwrap(), 14);
        assert_eq!(days(Some("days=0")).unwrap(), 1);
        assert_eq!(days(Some("days=7&days=+120")).unwrap(), 90);
        assert_eq!(days(Some("days=-99999999999999999999999")).unwrap(), 1);
        assert!(days(Some("days=1.5")).is_err());
        assert!(days(Some("days=week")).is_err());
    }
}
