//! Rows the push tests make and read. Every row hangs off a fresh account
//! ([`crate::jobs::test_ctx::new_user`]); dropping the account removes its
//! devices, preferences and delivery rows (`ON DELETE CASCADE`).

use crate::registry::Ctx;
use crate::testing::Env;

use super::fake_fcm::Fake;

/// A token unique to this test run, starting `tag`.
pub fn token(tag: &str) -> String {
    format!("{tag}-{}", uuid::Uuid::new_v4().simple())
}

/// An active device of `user` with `token`, in time zone `tz`.
pub async fn device(env: &Env, user: &str, token: &str, tz: Option<&str>) {
    sqlx::query(
        "INSERT INTO user_push_device (id, user_id, token, platform, timezone, is_active, failure_count, last_seen_at) \
         VALUES (?, ?, ?, 'android', ?, 1, 0, UTC_TIMESTAMP(6))",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(user)
    .bind(token)
    .bind(tz)
    .execute(&env.core.pool)
    .await
    .unwrap();
}

/// `user`'s preferences: quiet hours `start`-`end` in `tz`, `muted`
/// categories (a JSON list).
pub async fn prefs(env: &Env, user: &str, start: i16, end: i16, tz: &str, muted: &str) {
    sqlx::query(
        "INSERT INTO user_push_preference (user_id, push_enabled, engagement_enabled, muted_categories, quiet_start, \
         quiet_end, timezone) VALUES (?, 1, 1, CAST(? AS JSON), ?, ?, ?)",
    )
    .bind(user)
    .bind(muted)
    .bind(start)
    .bind(end)
    .bind(tz)
    .execute(&env.core.pool)
    .await
    .unwrap();
}

/// `user`'s delivery rows as `(dedupe_key, status, source)`, sorted.
pub async fn logged(env: &Env, user: &str) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT dedupe_key, status, source FROM push_delivery_log WHERE user_id = ? ORDER BY dedupe_key, status",
    )
    .bind(user)
    .fetch_all(&env.core.pool)
    .await
    .unwrap()
}

/// Whether `token` is still active, and its failure count.
pub async fn token_state(env: &Env, token: &str) -> (bool, i32) {
    sqlx::query_as("SELECT is_active, failure_count FROM user_push_device WHERE token = ?")
        .bind(token)
        .fetch_one(&env.core.pool)
        .await
        .unwrap()
}

/// A context whose settings point at `fcm`. Give each user [`prefs`] with
/// `start == end` (never quiet) so a test passes at any hour.
pub fn push_ctx(env: &Env, fcm: &Fake) -> Ctx {
    crate::jobs::test_ctx::ctx(env, 0, |s| fcm.configure(s))
}

/// The messages for `name` on this test's queue, due entries included.
pub async fn queued(env: &Env, name: &str) -> Vec<crate::message::Message> {
    let mut conn = env.redis.clone();
    let list: Vec<String> =
        redis::cmd("LRANGE").arg(&env.prefix).arg(0).arg(-1).query_async(&mut conn).await.unwrap_or_default();
    let due: Vec<String> = redis::cmd("ZRANGE")
        .arg(format!("{}:due", env.prefix))
        .arg(0)
        .arg(-1)
        .query_async(&mut conn)
        .await
        .unwrap_or_default();
    list.into_iter()
        .chain(due)
        .filter_map(|raw| crate::message::decode(raw.into_bytes()).ok())
        .filter(|m| m.task == name)
        .collect()
}
