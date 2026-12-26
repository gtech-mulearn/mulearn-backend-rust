//! A real Celery worker accepts what `platform::celery` queues.
//!
//! Ignored by default: it needs `tools/celery_echo_worker.py` running.
//! `CELERY_ECHO_BROKER=redis://127.0.0.1:6390/15 CELERY_ECHO_OUT=/tmp/echo.jsonl
//! cargo test -p platform --test celery_worker -- --ignored`

use std::time::Duration;

use platform::celery::{Broker, Task};
use serde_json::{Map, Value, json};

#[tokio::test]
#[ignore = "needs tools/celery_echo_worker.py on a local Redis"]
async fn celery_worker_accepts_rust_messages() {
    let url = std::env::var("CELERY_ECHO_BROKER").expect("CELERY_ECHO_BROKER");
    let out = std::env::var("CELERY_ECHO_OUT").expect("CELERY_ECHO_OUT");
    let _ = std::fs::remove_file(&out);
    let broker = Broker::connect(Some(&url), &[]).await.unwrap();

    let marker = uuid::Uuid::new_v4().to_string();
    let args = vec![json!({"link": "https://x/é", "n": 1}), json!(marker), json!(["a@example.com"])];
    broker.send(&Task::new("mu_celery.task.send_email", args.clone()).hidden()).await.unwrap();
    let mut kwargs = Map::new();
    kwargs.insert("variant".into(), json!("B"));
    let push = Task { kwargs, ..Task::new("mu_celery.push_tasks.send_activity_push", vec![json!(marker)]) };
    broker.send(&push).await.unwrap();

    let mut seen = Vec::new();
    for _ in 0..100 {
        if let Ok(text) = std::fs::read_to_string(&out) {
            seen = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).collect();
            if seen.len() >= 2 {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(seen.len(), 2, "worker recorded {seen:?}");
    assert_eq!(seen[0], json!({"task": "mu_celery.task.send_email", "args": args, "kwargs": {}}));
    assert_eq!(
        seen[1],
        json!({"task": "mu_celery.push_tasks.send_activity_push", "args": [marker], "kwargs": {"variant": "B"}})
    );
}
