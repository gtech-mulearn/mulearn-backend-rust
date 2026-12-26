//! Django's `api/push/sender.deliver` for a test push: one user, one
//! message, sent at once (`source` `test`, `kind` `TEST`).
//!
//! A user who already has a `sent` or `failed` row under the key is skipped.
//! The kill switch and having no active device are the only checks a test
//! push meets (`policy.decide`); either writes a skip row under its own key.
//! The user's tokens then take their share of the global per-minute budget
//! in Django's cache (`push:rate:<minute>`, shared with the Python
//! workers); over it, nothing is sent and the wait is reported. Each token
//! gets one FCM call; a dead token is retired, any other failure counts
//! towards retiring it at ten. One `push_delivery_log` row says whether any
//! device got it.

use platform::envelope::ApiResult;
use platform::fcm::{MAX_TOKENS_PER_CALL, TokenResult};
use platform::sql::marks;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::config::store;
use crate::NotifyState;

/// The source of a test push.
pub const SOURCE: &str = "test";
/// The kind of a test push.
pub const KIND: &str = "TEST";
/// Failures (other than a dead token) after which a token is retired.
pub const RETIRE_AFTER: i32 = 10;

/// `throttle.reserve`'s cache step, in one atomic script: start the
/// minute's counter at 0 (kept 120 seconds), add `ARGV[1]`, and give it back
/// when that passes `ARGV[2]`. Answers whether the sends were reserved.
/// The worker's push jobs share it.
pub const RESERVE: &str = "redis.call('SET', KEYS[1], 0, 'EX', 120, 'NX') \
    local used = redis.call('INCRBY', KEYS[1], ARGV[1]) \
    if used > tonumber(ARGV[2]) then redis.call('DECRBY', KEYS[1], ARGV[1]) return 0 end return 1";

/// What a delivery did (`DeliveryResult.as_dict()`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Users who got it on at least one device.
    pub sent: i64,
    /// Users whose every device failed.
    pub failed: i64,
    /// Skipped users by reason.
    pub skipped: Option<&'static str>,
    /// Seconds to wait when the budget was spent (0: not throttled).
    pub retry_after: i64,
}

impl Outcome {
    /// The outcome as Django reports it.
    ///
    /// ```
    /// use notify::push::sender::Outcome;
    /// let o = Outcome { skipped: Some("no_device"), ..Outcome::default() };
    /// assert_eq!(o.to_json().to_string(),
    ///     r#"{"sent":0,"failed":0,"skipped":{"no_device":1},"deferred":0,"retry_after":0}"#);
    /// ```
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut skipped = Map::new();
        if let Some(reason) = self.skipped {
            skipped.insert(reason.to_owned(), json!(1));
        }
        json!({"sent": self.sent, "failed": self.failed, "skipped": skipped, "deferred": 0,
               "retry_after": self.retry_after})
    }
}

/// `policy.truncate`: whitespace runs made one space, then cut to `limit`
/// characters with an ellipsis.
///
/// ```
/// use notify::push::sender::truncate;
/// assert_eq!(truncate("  a \n b  ", 10), "a b");
/// assert_eq!(truncate("abcd efgh", 6), "abcd…");
/// assert_eq!(truncate("abcdef", 6), "abcdef");
/// ```
#[must_use]
pub fn truncate(text: &str, limit: usize) -> String {
    let text = text.split(platform::py::is_space).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    format!("{}…", platform::py::prefix(&text, limit.saturating_sub(1)).trim_end_matches(platform::py::is_space))
}

/// The budget's cache name for the minute of `now` (Unix seconds) and the
/// wait until the next minute when it is spent.
///
/// ```
/// assert_eq!(notify::push::sender::window(120), ("push:rate:2".to_owned(), 60));
/// assert_eq!(notify::push::sender::window(179), ("push:rate:2".to_owned(), 1));
/// ```
#[must_use]
pub fn window(now: i64) -> (String, i64) {
    (format!("push:rate:{}", now.div_euclid(60)), (60 - now.rem_euclid(60)).max(1))
}

/// The test message: its title, body and app route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Title.
    pub title: String,
    /// Body.
    pub body: String,
    /// App route.
    pub route: Option<String>,
}

/// Writes one delivery row (`bulk_create(..., ignore_conflicts=True)`).
async fn log_row(
    conn: &mut MySqlConnection,
    user: &str,
    key: &str,
    status: &str,
    m: &Message,
    devices: usize,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT IGNORE INTO push_delivery_log (id, user_id, source, kind, variant, campaign_id, dedupe_key, status, \
         title, body, route, device_count, opened_at, created_at) \
         VALUES (?, ?, ?, ?, NULL, NULL, ?, ?, ?, ?, ?, ?, NULL, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user)
    .bind(SOURCE)
    .bind(KIND)
    .bind(platform::py::prefix(key, 160))
    .bind(status)
    .bind(truncate(&m.title, 100))
    .bind(truncate(&m.body, 240))
    .bind(&m.route)
    .bind(i64::try_from(devices).unwrap_or(i64::MAX))
    .bind(platform::time::now_micros())
    .execute(conn)
    .await?;
    Ok(())
}

/// Runs `sql` with `{marks}` for `tokens` (nothing for none).
async fn on_tokens(conn: &mut MySqlConnection, sql: &str, tokens: &[&str]) -> ApiResult<()> {
    if tokens.is_empty() {
        return Ok(());
    }
    let sql = sql.replace("{marks}", &marks(tokens.len()));
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for t in tokens {
        q = q.bind(*t);
    }
    q.execute(conn).await?;
    Ok(())
}

/// Retires dead tokens and counts the other failures (Django's three
/// updates, which leave `updated_at` alone). The worker's push jobs share it.
///
/// # Errors
/// The database fails.
pub async fn keep_books(conn: &mut MySqlConnection, outcomes: &[TokenResult]) -> ApiResult<()> {
    let dead: Vec<&str> = outcomes.iter().filter(|o| o.dead()).map(|o| o.token.as_str()).collect();
    let soft: Vec<&str> = outcomes.iter().filter(|o| !o.ok && !o.dead()).map(|o| o.token.as_str()).collect();
    on_tokens(conn, "UPDATE user_push_device SET is_active = 0 WHERE token IN ({marks})", &dead).await?;
    on_tokens(conn, "UPDATE user_push_device SET failure_count = failure_count + 1 WHERE token IN ({marks})", &soft)
        .await?;
    let retire = format!(
        "UPDATE user_push_device SET is_active = 0 WHERE token IN ({{marks}}) AND failure_count >= {RETIRE_AFTER}"
    );
    on_tokens(conn, &retire, &soft).await
}

/// Sends `m` to `user`'s devices under `key` at `now` (UTC).
///
/// # Errors
/// The database fails.
pub async fn deliver(
    st: &NotifyState,
    user: &str,
    m: &Message,
    key: &str,
    now: chrono::NaiveDateTime,
) -> ApiResult<Outcome> {
    let mut conn = st.core.pool.acquire().await?;
    let done: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM push_delivery_log WHERE user_id = ? AND dedupe_key = ? AND status IN ('sent', 'failed')",
    )
    .bind(user)
    .bind(key)
    .fetch_one(&mut *conn)
    .await?;
    if done > 0 {
        return Ok(Outcome::default());
    }
    let global = store::global(&store::load(&mut conn, &["global"], false).await?);
    let tokens: Vec<String> =
        sqlx::query_scalar("SELECT token FROM user_push_device WHERE user_id = ? AND is_active = 1 ORDER BY id")
            .bind(user)
            .fetch_all(&mut *conn)
            .await?;
    let skip = if platform::py::truthy(&global["kill_switch"]) {
        Some("skipped_disabled")
    } else if tokens.is_empty() {
        Some("no_device")
    } else {
        None
    };
    if let Some(reason) = skip {
        let skip_key = format!("{key}~{reason}:{}", now.format("%Y%m%d%H"));
        log_row(&mut conn, user, &skip_key, reason, m, 0).await?;
        return Ok(Outcome { skipped: Some(reason), ..Outcome::default() });
    }
    let (name, wait) = window(now.and_utc().timestamp());
    let per_minute = global["max_per_minute"].as_i64().unwrap_or(6000);
    let count = i64::try_from(tokens.len()).unwrap_or(i64::MAX);
    // No cache: send anyway, as Django does when Redis is down.
    let reserved = st.core.django_cache.eval::<i64>("push_rate", RESERVE, &name, &[count, per_minute]).await;
    if reserved == Some(0) {
        return Ok(Outcome { retry_after: wait, ..Outcome::default() });
    }
    let title = truncate(&m.title, 100);
    let body = truncate(&m.body, 240);
    let data: Map<String, Value> = [
        ("route", json!(m.route.as_deref().unwrap_or(""))),
        ("kind", json!(KIND)),
        ("source", json!(SOURCE)),
        ("dedupe_key", json!(key)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    let mut outcomes = Vec::with_capacity(tokens.len());
    for batch in tokens.chunks(MAX_TOKENS_PER_CALL) {
        match st.fcm.send_multicast(batch, &title, &body, &data).await {
            Ok(got) => outcomes.extend(got),
            Err(err) => {
                tracing::error!(error = %err, kind = KIND, tokens = batch.len(), "push: FCM call failed");
                let failed =
                    |t: &String| TokenResult { token: t.clone(), ok: false, error_code: Some("CALL_FAILED".into()) };
                outcomes.extend(batch.iter().map(failed));
            }
        }
    }
    let sent = outcomes.iter().any(|o| o.ok);
    let logged = Message { title, body, route: m.route.clone() };
    log_row(&mut conn, user, key, if sent { "sent" } else { "failed" }, &logged, tokens.len()).await?;
    keep_books(&mut conn, &outcomes).await?;
    Ok(Outcome { sent: i64::from(sent), failed: i64::from(!sent), ..Outcome::default() })
}
