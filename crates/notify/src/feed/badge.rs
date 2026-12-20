//! `GET notification/unread-count/`: the unread badge.
//!
//! The badge is the number of unread rows the feed shows: the user's own
//! unexpired, unarchived unread rows plus the broadcasts they see and have
//! not read or archived. Django counted own rows only, expired ones
//! included, so the badge and the feed disagreed (W2-NTF-2; owner decision).
//!
//! The count is cached for 60 seconds in Django's cache under Django's key
//! (`notif:unread:<user id>`), so every write that changes it, in Django or
//! here, drops the same key. A cache outage falls back to the database.

use axum::extract::State;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::django_cache::DjangoCache;
use platform::envelope::{ApiResult, ok};
use platform::time::now_micros;
use serde_json::json;

use super::list::{Filters, count};
use crate::NotifyState;

/// Seconds a cached count is reused (Django's `NOTIFICATION_UNREAD_COUNT_CACHE_TTL`).
pub const TTL_SECS: u64 = 60;

/// The cache key of a user's badge, without Django's `:1:` prefix.
///
/// ```
/// assert_eq!(notify::feed::badge::key("u-1"), "notif:unread:u-1");
/// ```
pub fn key(user_id: &str) -> String {
    format!("notif:unread:{user_id}")
}

/// Drops the cached badge of each user, after a write that may change what
/// their feed shows as unread. Best effort, like every Django cache call.
pub async fn invalidate(cache: &DjangoCache, user_ids: &[&str]) {
    let keys: Vec<String> = user_ids.iter().map(|id| key(id)).collect();
    if keys.is_empty() {
        return;
    }
    cache.delete(&keys.iter().map(String::as_str).collect::<Vec<_>>()).await;
}

/// The handler.
pub async fn unread_count(State(st): State<NotifyState>, user: AuthUser) -> ApiResult<Response> {
    let cache = &st.core.django_cache;
    let key = key(user.id());
    let cached = cache.get_int("notif_badge_get", &key).await;
    let unread = if let Some(n) = cached {
        n
    } else {
        let unread = Filters { is_read: Some(false), ..Filters::default() };
        let n = count(&st.core.pool, user.id(), now_micros(), &unread).await?;
        cache.set_int("notif_badge_set", &key, n, TTL_SECS).await;
        n
    };
    Ok(ok(&json!({ "unread_count": unread })))
}
