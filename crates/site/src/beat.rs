//! `GET public/beat-test-count/` (Django's `BeatTestCountAPI`): public.
//! `{count}`, the counter Django's Celery beat adds 1 to every minute in
//! Django's cache (`beat_test_count`), 0 when it is missing or the cache
//! cannot be read. It goes when the beat probe goes (ADR 0027, amended).

use axum::extract::State;
use axum::response::Response;
use platform::envelope;
use serde_json::json;

use crate::SiteState;

/// The counter's cache name (Django's `BEAT_TEST_COUNT_KEY`).
pub const KEY: &str = "beat_test_count";

/// The answer for a counter value.
///
/// ```
/// assert_eq!(site::beat::body(None), serde_json::json!({"count": 0}));
/// assert_eq!(site::beat::body(Some(7)), serde_json::json!({"count": 7}));
/// ```
pub fn body(count: Option<i64>) -> serde_json::Value {
    json!({"count": count.unwrap_or(0)})
}

/// `GET public/beat-test-count/`.
pub async fn count(State(st): State<SiteState>) -> Response {
    envelope::ok(&body(st.core.django_cache.get_int("beat_test_count", KEY).await))
}
