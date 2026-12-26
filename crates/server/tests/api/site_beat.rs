//! `GET public/beat-test-count/`: the beat test counter in Django's cache.

use axum::http::StatusCode;
use serde_json::json;

use crate::common::{TestApp, cache};

const PATH: &str = "public/beat-test-count/";

#[tokio::test]
async fn the_count_is_read_from_djangos_cache() {
    let Some(t) = TestApp::start().await else { return };
    let mut cache = redis::Client::open(cache()).unwrap().get_multiplexed_async_connection().await.unwrap();
    let _: () = redis::cmd("SET").arg(":1:beat_test_count").arg(42).query_async(&mut cache).await.unwrap();
    assert_eq!(t.get(PATH, None).await.ok(), &json!({"count": 42}));
    let _: () = redis::cmd("DEL").arg(":1:beat_test_count").query_async(&mut cache).await.unwrap();
    assert_eq!(t.get(PATH, None).await.ok(), &json!({"count": 0}), "no count yet");
    assert_eq!(t.json("POST", PATH, None, &json!({})).await.status, StatusCode::METHOD_NOT_ALLOWED);
}
