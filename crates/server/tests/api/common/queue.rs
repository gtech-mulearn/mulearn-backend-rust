//! The Celery queue test apps write to: the bench Redis, database 4, which
//! no worker reads.

use base64::Engine as _;
use serde_json::Value;

/// The broker of every test app.
pub const BROKER: &str = "redis://127.0.0.1:6390/4";

/// Messages kept: the queue has no consumer, so older ones are dropped.
const KEEP: isize = 500;

/// Waits up to 5 s for a queued `task` with exactly `args` (hand-offs
/// queue in the background).
pub async fn wait_for_task(task: &str, args: &Value) {
    let mut seen = Vec::new();
    for _ in 0..100 {
        seen = queued(task).await;
        if seen.contains(args) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{task}{args} not queued; {} other(s) of it are", seen.len());
}

/// The arguments of every queued `task`, newest first; the messages stay
/// on the queue.
pub async fn queued(task: &str) -> Vec<Value> {
    bodies(task).await.into_iter().map(|b| b[0].clone()).collect()
}

/// The bodies (`[args, kwargs, embed]`) of every queued `task`, newest
/// first; the messages stay on the queue.
pub async fn bodies(task: &str) -> Vec<Value> {
    let mut conn = redis::Client::open(BROKER).unwrap().get_multiplexed_async_connection().await.unwrap();
    let raw: Vec<String> = redis::cmd("LRANGE").arg("celery").arg(0).arg(-1).query_async(&mut conn).await.unwrap();
    let _: () = redis::cmd("LTRIM").arg("celery").arg(0).arg(KEEP - 1).query_async(&mut conn).await.unwrap();
    raw.iter().filter_map(|m| body_of(m, task)).collect()
}

/// Waits up to 5 s for a queued `task` whose body `wanted` accepts.
pub async fn wait_for_body(task: &str, wanted: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..100 {
        if let Some(body) = bodies(task).await.into_iter().find(|b| wanted(b)) {
            return body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no {task} like that queued");
}

/// The body of the protocol 2 message `raw` when it runs `task`.
fn body_of(raw: &str, task: &str) -> Option<Value> {
    let message: Value = serde_json::from_str(raw).ok()?;
    if message["headers"]["task"] != task {
        return None;
    }
    let body = base64::engine::general_purpose::STANDARD.decode(message["body"].as_str()?).ok()?;
    serde_json::from_slice(&body).ok()
}

/// The Redis database of Django's cache in every test app:
/// `MULEARN_RS_TEST_CACHE_REDIS`, else database 1. Runs on different test
/// databases at once each name their own, or one run's cached roles reach
/// the other's users (the seeded ids are the same).
pub fn cache() -> &'static str {
    static URL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        std::env::var("MULEARN_RS_TEST_CACHE_REDIS").unwrap_or_else(|_| "redis://127.0.0.1:6390/1".to_owned())
    });
    &URL
}

/// Waits up to 5 s for the newest `send_email` to `email` rendered with the
/// mail template `template` (the last part of its path), and answers its
/// context.
pub async fn wait_for_mail(template: &str, email: &str) -> Value {
    for _ in 0..100 {
        let found = queued("mu_celery.task.send_email").await.into_iter().find(|args| {
            args[0]["email"] == email && args[2].as_array().and_then(|a| a.last()).is_some_and(|t| t == template)
        });
        if let Some(args) = found {
            return args[0].clone();
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no {template} mail to {email} queued");
}

/// The bodies of every queued `task` on the Rust worker's list
/// (`platform::celery::RUST_QUEUE`), newest first; the messages stay.
pub async fn worker_bodies(task: &str) -> Vec<Value> {
    let list = platform::celery::RUST_QUEUE;
    let mut conn = redis::Client::open(BROKER).unwrap().get_multiplexed_async_connection().await.unwrap();
    let raw: Vec<String> = redis::cmd("LRANGE").arg(list).arg(0).arg(-1).query_async(&mut conn).await.unwrap();
    let _: () = redis::cmd("LTRIM").arg(list).arg(0).arg(KEEP - 1).query_async(&mut conn).await.unwrap();
    raw.iter().filter_map(|m| body_of(m, task)).collect()
}

/// Waits up to 5 s for a `task` with exactly `args` on the Rust worker's list.
pub async fn wait_for_worker_job(task: &str, args: &Value) {
    for _ in 0..100 {
        if worker_bodies(task).await.iter().any(|b| &b[0] == args) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{task}{args} not queued for the Rust worker");
}
