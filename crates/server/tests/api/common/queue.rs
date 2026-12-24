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
async fn queued(task: &str) -> Vec<Value> {
    let mut conn = redis::Client::open(BROKER).unwrap().get_multiplexed_async_connection().await.unwrap();
    let raw: Vec<String> = redis::cmd("LRANGE").arg("celery").arg(0).arg(-1).query_async(&mut conn).await.unwrap();
    let _: () = redis::cmd("LTRIM").arg("celery").arg(0).arg(KEEP - 1).query_async(&mut conn).await.unwrap();
    raw.iter().filter_map(|m| args_of(m, task)).collect()
}

/// The arguments of the protocol 2 message `raw` when it runs `task`.
fn args_of(raw: &str, task: &str) -> Option<Value> {
    let message: Value = serde_json::from_str(raw).ok()?;
    if message["headers"]["task"] != task {
        return None;
    }
    let body = base64::engine::general_purpose::STANDARD.decode(message["body"].as_str()?).ok()?;
    let body: Value = serde_json::from_slice(&body).ok()?;
    Some(body[0].clone())
}

/// The Redis database of Django's cache in every test app.
pub const CACHE: &str = "redis://127.0.0.1:6390/1";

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
