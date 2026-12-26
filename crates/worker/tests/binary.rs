//! The `mulearn-worker` binary end to end on Redis 6390/14 and `mu_test`: it
//! starts from the settings, answers its probes, drops a message it does not
//! serve while logging only the task's id and name (W5-CEL-1), counts it in
//! `/metrics`, and stops cleanly on SIGTERM; it refuses an unknown scheduled
//! job and runs one job by hand.

#[path = "../src/test_env.rs"]
mod test_env;

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use platform::celery::{Task, message};
use serde_json::json;

/// The worker under test, killed when the test fails before it stops it
/// (a failed assert or a mutant would otherwise leave it polling for good).
struct Running(Option<Child>);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            child.kill().ok();
            child.wait().ok();
        }
    }
}

#[tokio::test]
async fn the_binary_serves_drops_unserved_tasks_quietly_and_stops_on_sigterm() {
    let Some(_vars) = test_env::vars() else { return };
    let env_file = std::env::var("MULEARN_RS_TEST_ENV_FILE").unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let queue = format!("wtest-bin-{}", uuid::Uuid::new_v4().simple());
    let child = Command::new(env!("CARGO_BIN_EXE_mulearn-worker"))
        .env("MULEARN_RS_ENV_FILE", &env_file)
        .envs(test_env::overrides())
        .env("MULEARN_RS_WORKER_ADDR", format!("127.0.0.1:{port}"))
        .env("MULEARN_RS_WORKER_QUEUE", &queue)
        .env("MULEARN_RS_WORKER_NAME", "bin")
        .env("RUST_LOG", "info")
        .env_remove("MULEARN_RS_LOG_FORMAT")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut running = Running(Some(child));
    let base = format!("http://127.0.0.1:{port}");
    let http = reqwest::Client::new();
    let mut up = false;
    for _ in 0..300 {
        if http.get(format!("{base}/healthz")).send().await.is_ok_and(|r| r.status() == 200) {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(up, "the worker answers /healthz");
    assert_eq!(http.get(format!("{base}/readyz")).send().await.unwrap().status(), 200);

    let client = redis::Client::open(test_env::REDIS).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let task = Task::new("worker_test.nobody", vec![json!("bin-secret-1")]).for_rust_worker();
    let raw = message(&task, &id, "gen1@test").to_string();
    redis::cmd("LPUSH").arg(&queue).arg(raw).query_async::<i64>(&mut conn).await.unwrap();
    let mut dropped = false;
    for _ in 0..250 {
        let body = http.get(format!("{base}/metrics")).send().await.unwrap().text().await.unwrap();
        if body.contains(r#"mulearn_worker_dropped_total{task="unknown",reason="unknown_task"} 1"#) {
            dropped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(dropped, "the drop is counted");

    let child = running.0.take().expect("still running");
    let pid = child.id().to_string();
    assert!(Command::new("kill").args(["-TERM", &pid]).status().unwrap().success());
    let output =
        tokio::time::timeout(Duration::from_secs(15), tokio::task::spawn_blocking(move || child.wait_with_output()))
            .await
            .expect("the worker stops within its drain time")
            .unwrap()
            .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let keys: Vec<String> = redis::cmd("KEYS").arg(format!("{queue}*")).query_async(&mut conn).await.unwrap();
    if !keys.is_empty() {
        redis::cmd("DEL").arg(&keys).query_async::<i64>(&mut conn).await.unwrap();
    }
    assert!(output.status.success(), "{text}");
    assert!(text.contains("mulearn-worker serving") && text.contains("consumer stopped"), "{text}");
    assert!(
        text.contains("unregistered task dropped") && text.contains(&id) && text.contains("worker_test.nobody"),
        "{text}"
    );
    assert!(!text.contains("bin-secret"), "{text}");
}

/// Runs the binary with `args` and `env` to its end: success and output.
fn finish(args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let env_file = std::env::var("MULEARN_RS_TEST_ENV_FILE").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mulearn-worker"))
        .args(args)
        .env("MULEARN_RS_ENV_FILE", &env_file)
        .envs(test_env::overrides())
        .envs(env.iter().copied())
        .env("MULEARN_RS_WORKER_ADDR", "127.0.0.1:0")
        .env_remove("MULEARN_RS_LOG_FORMAT")
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    (output.status.success(), text)
}

#[test]
fn the_binary_refuses_an_unknown_scheduled_job_and_runs_one_job_by_hand() {
    let Some(_vars) = test_env::vars() else { return };
    let (ok, text) = finish(&[], &[("MULEARN_RS_WORKER_SCHEDULE", "mu_celery.nope")]);
    assert!(!ok && text.contains("mu_celery.nope is not a scheduled job"), "{text}");
    let job = "mu_celery.event_cron.transition_event_statuses_task";
    let (ok, text) = finish(&["run", job, "--dry-run"], &[]);
    assert!(ok && text.contains(&format!("{job} (dry run, nothing kept): completed=")), "{text}");
    let (ok, text) = finish(&["run", job, "--wet"], &[]);
    assert!(!ok && text.contains("usage: mulearn-worker [run <job> [--dry-run]]"), "{text}");
}
