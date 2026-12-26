//! The `mulearn-worker` binary end to end on Redis 6390/14 and `mu_test`: it
//! starts from the settings, answers its probes, drops a message it does not
//! serve while logging only the task's id and name (W5-CEL-1), counts it in
//! `/metrics`, and stops cleanly on SIGTERM; it refuses an unknown scheduled
//! job and runs one job by hand. A worker a test started never outlives it:
//! a failed assertion kills it ([`Reaped`]) and a run that does not end in
//! time is killed ([`finish`]).

#[path = "../src/test_env.rs"]
mod test_env;

use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use platform::celery::{Task, message};
use serde_json::json;

/// A started worker, killed when the test ends before it was waited for (a
/// failed assertion unwinds through the drop).
struct Reaped(Option<Child>);

impl Reaped {
    /// The worker, no longer killed on drop.
    fn take(&mut self) -> Child {
        self.0.take().expect("the worker was already taken")
    }
}

impl Drop for Reaped {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Waits for `child` to end with its output, at most `limit`; past it the
/// process is killed and `None` answered.
fn wait_at_most(child: Child, limit: Duration) -> Option<Output> {
    let pid = child.id().to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let Ok(output) = rx.recv_timeout(limit) else {
        let _ = Command::new("kill").args(["-KILL", &pid]).status();
        return None;
    };
    Some(output.expect("the worker's output"))
}

#[test]
fn a_worker_is_killed_when_its_test_fails_or_it_overstays() {
    let sleeper = || Command::new("sleep").arg("30").stdout(Stdio::piped()).spawn().unwrap();
    let pid = {
        let reaped = Reaped(Some(sleeper()));
        reaped.0.as_ref().unwrap().id()
    };
    let alive = |pid: u32| {
        Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().unwrap().success()
    };
    assert!(!alive(pid), "dropping the guard killed and reaped the process");
    let child = sleeper();
    let pid = child.id();
    assert!(wait_at_most(child, Duration::from_millis(200)).is_none(), "an overstaying process answers None");
    let gone = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        !alive(pid)
    });
    assert!(gone, "and is killed");
    let quick = Command::new("true").stdout(Stdio::piped()).spawn().unwrap();
    assert!(wait_at_most(quick, Duration::from_secs(10)).is_some_and(|o| o.status.success()));
    let mut reaped = Reaped(Some(Command::new("true").spawn().unwrap()));
    assert!(reaped.take().wait().unwrap().success());
}

#[tokio::test]
async fn the_binary_serves_drops_unserved_tasks_quietly_and_stops_on_sigterm() {
    let Some(_vars) = test_env::vars() else { return };
    let env_file = std::env::var("MULEARN_RS_TEST_ENV_FILE").unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let queue = format!("wtest-bin-{}", uuid::Uuid::new_v4().simple());
    let mut worker = Reaped(Some(
        Command::new(env!("CARGO_BIN_EXE_mulearn-worker"))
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
            .unwrap(),
    ));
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

    let child = worker.take();
    let pid = child.id().to_string();
    assert!(Command::new("kill").args(["-TERM", &pid]).status().unwrap().success());
    let output = tokio::task::spawn_blocking(move || wait_at_most(child, Duration::from_secs(15))).await.unwrap();
    let output = output.expect("the worker stops within its drain time");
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

/// Runs the binary with `args` and `env` to its end, killed after a minute:
/// success and output.
fn finish(args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let env_file = std::env::var("MULEARN_RS_TEST_ENV_FILE").unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_mulearn-worker"))
        .args(args)
        .env("MULEARN_RS_ENV_FILE", &env_file)
        .envs(test_env::overrides())
        .envs(env.iter().copied())
        .env("MULEARN_RS_WORKER_ADDR", "127.0.0.1:0")
        .env_remove("MULEARN_RS_LOG_FORMAT")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let output = wait_at_most(child, Duration::from_secs(60)).expect("the worker ends within a minute");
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
