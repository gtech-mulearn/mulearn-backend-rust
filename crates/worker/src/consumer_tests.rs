//! Pipeline tests of [`super`] on Redis 6390/14 and `mu_test`: delivery,
//! redelivery, held etas, refusals, retries, deadlines, panics, exclusive
//! jobs and the drain.

use std::time::Duration;

use chrono::{TimeDelta, Utc};
use platform::celery::Task;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::*;
use crate::due::Mover;
use crate::queue::message_for;
use crate::registry::Job;
use crate::stop::{self, Trigger};
use crate::test_jobs::{Echo, Flaky, Gate, Log, Panic, Single, Sleep};
use crate::testing::{Env, Lines, call, eventually};

/// A consumer running on its own task.
struct Running {
    trigger: Trigger,
    task: JoinHandle<anyhow::Result<()>>,
}

impl Running {
    fn start(consumer: Consumer) -> Self {
        let (trigger, stop) = stop::channel();
        Self { trigger, task: tokio::spawn(consumer.run(stop)) }
    }

    /// Raises the stop and waits for the drain.
    async fn stop(self) {
        self.trigger.raise();
        tokio::time::timeout(Duration::from_secs(10), self.task).await.unwrap().unwrap().unwrap();
    }
}

/// A registry serving `job` alone.
fn one<J: Job>(job: J) -> Registry {
    let mut r = Registry::default();
    r.add(job).unwrap();
    r
}

/// A mover for `env`'s queue, every 50 ms, until the trigger goes.
fn mover(env: &Env) -> Trigger {
    let (trigger, stop) = stop::channel();
    let m = Mover { queue: env.queue("w"), clock: crate::system_clock(), every: Duration::from_millis(50) };
    tokio::spawn(m.run(stop));
    trigger
}

/// Waits until the queue, the processing list and the due entries are empty.
async fn settled(env: &Env) -> bool {
    let keys = env.keys("w");
    for _ in 0..250 {
        if env.len(&keys.queue).await + env.len(&keys.processing).await + env.len(&keys.due).await == 0 {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[tokio::test]
async fn a_message_runs_once_and_is_acknowledged() {
    let Some(env) = Env::new().await else { return };
    let log = Log::default();
    let running = Running::start(env.consumer(one(Echo(log.clone())), "w").await);
    env.push(&call("worker_test.echo", json!(["hi", {"n": 2, "s": "é"}]), json!({"items": [3], "flag": true}))).await;
    assert!(eventually(|| !log.all().is_empty(), 5).await);
    assert!(settled(&env).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(log.all(), vec!["echo hi 2 é [3] true"]);
    running.stop().await;
    env.cleanup().await;
}

#[tokio::test]
async fn a_crash_before_the_acknowledgement_redelivers_it() {
    let Some(env) = Env::new().await else { return };
    let log = Log::default();
    let crashed = env.consumer(one(Gate { log: log.clone(), block: true }), "w").await;
    let (_trigger, stop) = stop::channel();
    let task = tokio::spawn(crashed.run(stop));
    env.push(&call("worker_test.gate", json!([]), json!({}))).await;
    assert!(eventually(|| log.count("start") == 1, 5).await);
    task.abort();
    let _ = task.await;
    assert_eq!(env.len(&env.keys("w").processing).await, 1, "left unacknowledged");
    let restarted = env.consumer(one(Gate { log: log.clone(), block: false }), "w").await;
    let running = Running::start(restarted);
    assert!(eventually(|| log.count("done") == 1, 5).await, "{:?}", log.all());
    assert!(settled(&env).await);
    assert_eq!(log.all(), vec!["start", "start", "done"]);
    running.stop().await;
    env.cleanup().await;
}

#[tokio::test]
async fn an_eta_is_held_as_a_due_entry_then_runs() {
    let Some(env) = Env::new().await else { return };
    let log = Log::default();
    let running = Running::start(env.consumer(one(Echo(log.clone())), "w").await);
    let mover = mover(&env);
    let eta = Utc::now() + TimeDelta::milliseconds(1500);
    let task = Task::new("worker_test.echo", vec![json!("later"), json!({"n": 1, "s": "s"}), json!([])]);
    env.push(&message_for(&task, "eta-1", Some(eta))).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let keys = env.keys("w");
    assert!(log.all().is_empty(), "ran before its eta");
    assert_eq!((env.len(&keys.queue).await, env.len(&keys.processing).await, env.len(&keys.due).await), (0, 0, 1));
    assert!(eventually(|| log.count("echo later 1 s [] false") == 1, 5).await);
    assert!(Utc::now() >= eta);
    assert!(settled(&env).await);
    mover.raise();
    running.stop().await;
    env.cleanup().await;
}

#[tokio::test]
async fn unknown_and_refused_messages_are_logged_without_their_arguments() {
    let Some(env) = Env::new().await else { return };
    let lines = Lines::global();
    let running = Running::start(env.consumer(Registry::default(), "w").await);
    let unknown = call("worker_test.nobody", json!(["secret-token-1"]), json!({"password": "secret-pass-2"}));
    let mut priority: Value =
        serde_json::from_str(&call("worker_test.nobody", json!(["secret-3"]), json!({}))).unwrap();
    priority["properties"]["priority"] = json!(9);
    env.push(&unknown).await;
    env.push(&priority.to_string()).await;
    env.push("{\"secret-4\": true").await;
    assert!(settled(&env).await);
    running.stop().await;
    let id = |raw: &str| serde_json::from_str::<Value>(raw).unwrap()["headers"]["id"].as_str().unwrap().to_owned();
    let text = lines.text();
    let line = |needle: &str| text.lines().find(|l| l.contains(needle)).unwrap_or_default().to_owned();
    let dropped = line(&id(&unknown));
    assert!(dropped.contains("unregistered task dropped") && dropped.contains("worker_test.nobody"), "{dropped}");
    let refused = line(&id(&priority.to_string()));
    assert!(refused.contains("priority above 0") && refused.contains("worker_test.nobody"), "{refused}");
    assert!(text.contains("not a JSON object"));
    for secret in ["secret-token-1", "secret-pass-2", "secret-3", "secret-4"] {
        assert!(!text.contains(secret), "{}", line(secret));
    }
    env.cleanup().await;
}

#[tokio::test]
async fn bad_arguments_kombu_types_and_expired_messages_never_run() {
    let Some(env) = Env::new().await else { return };
    let log = Log::default();
    let running = Running::start(env.consumer(one(Echo(log.clone())), "w").await);
    env.push(&call("worker_test.echo", json!([1, {"n": 1, "s": "s"}, []]), json!({}))).await;
    env.push(&call("worker_test.echo", json!(["a", {"n": 1, "s": "s"}, []]), json!({"is_admin": true}))).await;
    env.push(&call("worker_test.echo", json!(["a", {"n": 1, "s": "s"}, [], true, 5]), json!({}))).await;
    env.push(&call("worker_test.echo", json!(["a", {"__type__": "datetime", "__value__": "x"}, []]), json!({}))).await;
    let mut expired: Value =
        serde_json::from_str(&call("worker_test.echo", json!(["a", {"n": 1, "s": "s"}, []]), json!({}))).unwrap();
    expired["headers"]["expires"] = json!(crate::message::isoformat(Utc::now() - TimeDelta::seconds(1)));
    env.push(&expired.to_string()).await;
    assert!(settled(&env).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(log.all().is_empty(), "{:?}", log.all());
    running.stop().await;
    env.cleanup().await;
}

#[tokio::test]
async fn failures_are_retried_through_due_entries_up_to_the_policy() {
    let Some(env) = Env::new().await else { return };
    let mover = mover(&env);
    for (fails, fatal, tries) in [(2, false, 3), (5, false, 3), (5, true, 1)] {
        let log = Log::default();
        let running = Running::start(env.consumer(one(Flaky::new(&log, fails, fatal)), "w").await);
        env.push(&call("worker_test.flaky", json!([]), json!({}))).await;
        assert!(eventually(|| log.all().len() == tries, 5).await, "{:?}", log.all());
        assert!(settled(&env).await);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let expected: Vec<String> = (0..tries).map(|n| format!("try {n} retries {n}")).collect();
        assert_eq!(log.all(), expected, "fails {fails}, fatal {fatal}");
        running.stop().await;
    }
    mover.raise();
    env.cleanup().await;
}

#[tokio::test]
async fn a_run_past_its_deadline_is_cancelled_and_a_panic_fails_only_its_message() {
    let Some(env) = Env::new().await else { return };
    let log = Log::default();
    let mut registry = one(Sleep(log.clone()));
    registry.add(Panic).unwrap();
    let running = Running::start(env.consumer(registry, "w").await);
    let mover = mover(&env);
    env.push(&call("worker_test.sleep", json!([3000]), json!({}))).await;
    env.push(&call("worker_test.panic", json!([]), json!({}))).await;
    env.push(&call("worker_test.sleep", json!([10]), json!({}))).await;
    assert!(eventually(|| log.count("done 10") == 1, 5).await, "the worker goes on: {:?}", log.all());
    assert!(settled(&env).await, "the cancelled and panicked messages were settled, not retried");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(log.count("start 3000"), 1);
    assert_eq!(log.count("done 3000"), 0, "cancelled at 500 ms");
    mover.raise();
    running.stop().await;
    env.cleanup().await;
}

#[tokio::test]
async fn a_stop_lets_running_handlers_finish_and_takes_no_new_message() {
    let Some(env) = Env::new().await else { return };
    let log = Log::default();
    let running = Running::start(env.consumer(one(Sleep(log.clone())), "w").await);
    env.push(&call("worker_test.sleep", json!([300]), json!({}))).await;
    assert!(eventually(|| log.count("start 300") == 1, 5).await);
    running.trigger.raise();
    env.push(&call("worker_test.sleep", json!([1]), json!({}))).await;
    tokio::time::timeout(Duration::from_secs(10), running.task).await.unwrap().unwrap().unwrap();
    assert_eq!(log.all(), vec!["start 300", "done 300"]);
    let keys = env.keys("w");
    assert_eq!((env.len(&keys.queue).await, env.len(&keys.processing).await), (1, 0), "the new message waits");
    env.cleanup().await;
}

#[tokio::test]
async fn a_stop_returns_what_did_not_finish_in_the_drain_time() {
    let Some(env) = Env::new().await else { return };
    let log = Log::default();
    let mut consumer = env.consumer(one(Gate { log: log.clone(), block: true }), "w").await;
    consumer.drain = Duration::from_millis(100);
    let running = Running::start(consumer);
    env.push(&call("worker_test.gate", json!([]), json!({}))).await;
    assert!(eventually(|| log.count("start") == 1, 5).await);
    running.stop().await;
    let keys = env.keys("w");
    assert_eq!((env.len(&keys.queue).await, env.len(&keys.processing).await), (1, 0), "returned to the queue");
    assert_eq!(log.all(), vec!["start"], "cancelled");
    env.cleanup().await;
}

#[tokio::test]
async fn exclusive_jobs_run_one_at_a_time() {
    let Some(env) = Env::new().await else { return };
    let log = Log::default();
    let running = Running::start(env.consumer(one(Single(log.clone())), "w").await);
    env.push(&call("worker_test.single", json!([]), json!({}))).await;
    env.push(&call("worker_test.single", json!([]), json!({}))).await;
    assert!(settled(&env).await);
    assert!(eventually(|| log.count("done") == 1, 5).await);
    assert_eq!(log.all(), vec!["start", "done"], "the second found the lock held and was dropped");
    env.push(&call("worker_test.single", json!([]), json!({}))).await;
    assert!(eventually(|| log.count("done") == 2, 5).await, "the lock was released: {:?}", log.all());
    running.stop().await;
    env.cleanup().await;
}

#[tokio::test]
async fn handlers_queue_follow_up_work_now_or_later() {
    let Some(env) = Env::new().await else { return };
    let queue = env.queue("w");
    let task = Task::new("worker_test.echo", vec![json!("x")]).for_rust_worker();
    queue.enqueue(&task, None).await.unwrap();
    queue.enqueue(&task, Some(Utc::now() - TimeDelta::seconds(1))).await.unwrap();
    let later = Utc::now() + TimeDelta::hours(1);
    let id = queue.enqueue(&task, Some(later)).await.unwrap();
    let keys = env.keys("w");
    assert_eq!((env.len(&keys.queue).await, env.len(&keys.due).await), (2, 1));
    let mut conn = env.redis.clone();
    let due: Vec<(Vec<u8>, f64)> =
        redis::cmd("ZRANGE").arg(&keys.due).arg(0).arg(-1).arg("WITHSCORES").query_async(&mut conn).await.unwrap();
    let held = crate::message::decode(due[0].0.clone()).unwrap();
    let at = crate::due::score(later);
    assert_eq!((held.id, held.eta.map(crate::due::score), due[0].1 as i64), (id, Some(at), at));
    env.cleanup().await;
}

/// Cross-check with real Celery 5.4 and kombu 5.x. `MULEARN_RS_CELERY_SEND`
/// names a script, kept outside the repository, that runs with the
/// backend's venv:
/// `Celery("worker_test", broker=BROKER).send_task("worker_test.echo",
/// args=[MARKER, {"n": 1, "s": "é"}, [1, 2]], kwargs={"flag": True},
/// queue=QUEUE, countdown=COUNTDOWN)`, called as
/// `script --broker redis://127.0.0.1:6390/14 --queue Q --marker M
/// [--countdown S]`, and prints the task id. Run with `--ignored`.
#[tokio::test]
#[ignore = "needs MULEARN_RS_CELERY_SEND, a script that sends with Celery itself"]
async fn messages_celery_itself_writes_run() {
    let Ok(script) = std::env::var("MULEARN_RS_CELERY_SEND") else { return };
    let Some(env) = Env::new().await else { return };
    let log = Log::default();
    let running = Running::start(env.consumer(one(Echo(log.clone())), "w").await);
    let mover = mover(&env);
    for countdown in [None, Some(2)] {
        let marker = format!("celery-{}", countdown.unwrap_or(0));
        let mut send = std::process::Command::new(&script);
        send.args(["--broker", crate::test_env::REDIS, "--queue", &env.prefix, "--marker", &marker]);
        if let Some(secs) = countdown {
            send.args(["--countdown", &secs.to_string()]);
        }
        let sent = Utc::now();
        let out = send.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let line = format!("echo {marker} 1 é [1, 2] true");
        assert!(eventually(|| log.count(&line) == 1, 10).await, "{:?}", log.all());
        if let Some(secs) = countdown {
            assert!(Utc::now() >= sent + TimeDelta::seconds(secs), "held until its countdown");
        }
    }
    assert!(settled(&env).await);
    mover.raise();
    running.stop().await;
    let mut conn = env.redis.clone();
    redis::cmd("DEL").arg(format!("_kombu.binding.{}", env.prefix)).query_async::<i64>(&mut conn).await.unwrap();
    env.cleanup().await;
}
