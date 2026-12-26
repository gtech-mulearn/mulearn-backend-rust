//! Work handed to Django's Celery workers (`mu_celery`), which stay Python
//! until wave 5 (ADR 0001).
//!
//! A task is queued exactly as Celery 5's `task.delay(...)` queues it: a
//! protocol 2 message, JSON, pushed onto the `celery` list of the Redis broker
//! (`CELERY_BROKER_URL`, Redis database 2). The worker sees no difference
//! between a message from Django and one from Rust.
//!
//! [`Broker::send`] waits for the broker; [`Broker::hand_off`] queues in the
//! background and never fails the request, as Django's password-reset mail
//! does (`utils/password_reset.py:_hand_off`).
//!
//! Jobs only the wave 5 Rust worker runs go on its own list, [`RUST_QUEUE`]
//! ([`Task::for_rust_worker`]), in the same message format: the Python
//! worker never sees them, and they wait there until the Rust worker starts.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use redis::aio::ConnectionManager;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;

/// The queue every `mu_celery` task uses (no `task_routes` in Django's settings).
pub const QUEUE: &str = "celery";

/// The list the wave 5 Rust worker consumes (discovery D, Q2: "Rust on its
/// own list"), for jobs no Python task can run.
pub const RUST_QUEUE: &str = "mulearn-rs";

/// How long one push waits for the broker.
pub const TIMEOUT: Duration = Duration::from_millis(500);

/// Background hand-offs waiting at once; more are dropped and logged
/// (Django: `MAX_PENDING_RESET_MAILS`).
const MAX_PENDING: usize = 64;

/// Celery's `argsrepr_maxsize` and `kwargsrepr_maxsize`.
const REPR_MAX: usize = 1024;

/// One task call: `name.delay(*args, **kwargs)`.
#[derive(Clone, Debug)]
pub struct Task {
    /// The task's registered name (`mu_celery.task.send_email`).
    pub name: &'static str,
    /// Positional arguments.
    pub args: Vec<Value>,
    /// Keyword arguments.
    pub kwargs: Map<String, Value>,
    /// Keep the arguments out of the message's display copies (`argsrepr`,
    /// `kwargsrepr`), which monitoring tools and worker logs show. Set for
    /// calls that carry a token or an address.
    pub hide_args: bool,
    /// The list the message is pushed onto: [`QUEUE`], or [`RUST_QUEUE`].
    pub queue: &'static str,
}

impl Task {
    /// A call with positional arguments only.
    #[must_use]
    pub fn new(name: &'static str, args: Vec<Value>) -> Self {
        Self { name, args, kwargs: Map::new(), hide_args: false, queue: QUEUE }
    }

    /// The same call, queued for the Rust worker ([`RUST_QUEUE`]).
    #[must_use]
    pub fn for_rust_worker(mut self) -> Self {
        self.queue = RUST_QUEUE;
        self
    }

    /// The same call, its arguments hidden from display copies.
    #[must_use]
    pub fn hidden(mut self) -> Self {
        self.hide_args = true;
        self
    }
}

/// Why a task was not queued.
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    /// No broker URL was configured, or it was unreachable at startup.
    #[error("no Celery broker configured")]
    NotConfigured,
    /// The broker did not answer within [`TIMEOUT`].
    #[error("Celery broker did not answer in time")]
    Timeout,
    /// The broker refused the push.
    #[error("Celery broker: {0}")]
    Redis(#[from] redis::RedisError),
}

/// A handle on the Celery broker, or none when it is not configured or was
/// unreachable at startup. Cheap to clone.
#[derive(Clone)]
pub struct Broker {
    conn: Option<ConnectionManager>,
    pending: Arc<Semaphore>,
}

impl std::fmt::Debug for Broker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Broker").field(&self.conn.is_some()).finish()
    }
}

impl Broker {
    /// Connects to `url`. An unreachable broker is logged and left out; a
    /// malformed URL is an error.
    pub async fn connect(url: Option<&str>) -> anyhow::Result<Self> {
        let pending = Arc::new(Semaphore::new(MAX_PENDING));
        let Some(url) = url else { return Ok(Self { conn: None, pending }) };
        let client = redis::Client::open(url)?;
        let conn = match ConnectionManager::new(client).await {
            Ok(conn) => Some(conn),
            Err(err) => {
                tracing::warn!(error = %err, "Celery broker unreachable; queued work will fail");
                None
            }
        };
        Ok(Self { conn, pending })
    }

    /// The connection, for tests that read the queue.
    pub fn connection(&self) -> Option<ConnectionManager> {
        self.conn.clone()
    }

    /// Queues `task` and returns its id.
    pub async fn send(&self, task: &Task) -> Result<String, SendError> {
        let mut conn = self.conn.clone().ok_or(SendError::NotConfigured)?;
        let id = uuid::Uuid::new_v4().to_string();
        let message = message(task, &id, &origin()).to_string();
        let mut cmd = redis::cmd("LPUSH");
        cmd.arg(task.queue).arg(message);
        tokio::time::timeout(TIMEOUT, cmd.query_async::<i64>(&mut conn)).await.map_err(|_| SendError::Timeout)??;
        Ok(id)
    }

    /// Queues `task` in the background, after the caller has committed. A
    /// failure is logged under `label` (never with the arguments) and does not
    /// reach the caller; when [`MAX_PENDING`] hand-offs are already waiting the
    /// task is dropped and logged.
    pub fn hand_off(&self, task: Task, label: &'static str) {
        self.hand_off_all(vec![task], label);
    }

    /// Queues `tasks` one after another in the background, holding one
    /// pending slot for all of them, so one commit's tasks are kept or
    /// dropped together ([`Broker::hand_off`]).
    pub fn hand_off_all(&self, tasks: Vec<Task>, label: &'static str) {
        let Some(first) = tasks.first() else { return };
        let Ok(slot) = self.pending.clone().try_acquire_owned() else {
            tracing::error!(task = first.name, count = tasks.len(), label, "celery hand-off dropped: too many pending");
            return;
        };
        let broker = self.clone();
        tokio::spawn(async move {
            for task in &tasks {
                if let Err(err) = broker.send(task).await {
                    tracing::error!(task = task.name, label, error = %err, "celery hand-off failed");
                }
            }
            drop(slot);
        });
    }
}

/// `gen<pid>@<host>`, Celery's `origin` header for a producer.
fn origin() -> String {
    format!("gen{}@mulearn-rs", std::process::id())
}

/// The broker message for `task` (kombu's Redis transport format, Celery
/// message protocol 2), as `task.delay()` writes it.
pub fn message(task: &Task, id: &str, origin: &str) -> Value {
    let args = Value::Array(task.args.clone());
    let kwargs = Value::Object(task.kwargs.clone());
    let body = json!([args, kwargs, {"callbacks": null, "errbacks": null, "chain": null, "chord": null}]);
    let (argsrepr, kwargsrepr) = if task.hide_args {
        ("(hidden)".to_owned(), "(hidden)".to_owned())
    } else {
        (clip(crate::py::repr(&args)), clip(crate::py::repr(&kwargs)))
    };
    json!({
        "body": base64::engine::general_purpose::STANDARD.encode(body.to_string()),
        "content-encoding": "utf-8",
        "content-type": "application/json",
        "headers": {
            "lang": "py",
            "task": task.name,
            "id": id,
            "shadow": null,
            "eta": null,
            "expires": null,
            "group": null,
            "group_index": null,
            "retries": 0,
            "timelimit": [null, null],
            "root_id": id,
            "parent_id": null,
            "argsrepr": argsrepr,
            "kwargsrepr": kwargsrepr,
            "origin": origin,
            "ignore_result": false,
            "replaced_task_nesting": 0,
            "stamped_headers": null,
            "stamps": {},
        },
        "properties": {
            "correlation_id": id,
            "reply_to": uuid::Uuid::new_v4().to_string(),
            "delivery_mode": 2,
            "delivery_info": {"exchange": "", "routing_key": task.queue},
            "priority": 0,
            "body_encoding": "base64",
            "delivery_tag": uuid::Uuid::new_v4().to_string(),
        },
    })
}

fn clip(text: String) -> String {
    match text.char_indices().nth(REPR_MAX) {
        Some((end, _)) => text[..end].to_owned(),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body_of(m: &Value) -> Value {
        let raw = base64::engine::general_purpose::STANDARD.decode(m["body"].as_str().unwrap()).unwrap();
        serde_json::from_slice(&raw).unwrap()
    }

    #[test]
    fn message_matches_what_celery_writes() {
        // Fields and values captured from Celery 5.4 / kombu 5.7 `send_task` on Redis.
        let task = Task::new("mu_celery.task.send_email", vec![json!({"k": "é"}), json!("Subj"), json!(["a@x.org"])]);
        let m = message(&task, "id-1", "gen1@h");
        assert_eq!(
            body_of(&m),
            json!([[{"k": "é"}, "Subj", ["a@x.org"]], {}, {"callbacks": null, "errbacks": null, "chain": null, "chord": null}])
        );
        let h = &m["headers"];
        assert_eq!(
            (h["task"].as_str(), h["id"].as_str(), h["root_id"].as_str()),
            (Some(task.name), Some("id-1"), Some("id-1"))
        );
        assert_eq!(h["argsrepr"], "[{'k': 'é'}, 'Subj', ['a@x.org']]");
        assert_eq!(h["kwargsrepr"], "{}");
        assert_eq!((h["lang"].as_str(), h["retries"].as_i64()), (Some("py"), Some(0)));
        let p = &m["properties"];
        assert_eq!(p["delivery_info"], json!({"exchange": "", "routing_key": "celery"}));
        assert_eq!((p["correlation_id"].as_str(), p["body_encoding"].as_str()), (Some("id-1"), Some("base64")));
        assert_eq!(
            (m["content-type"].as_str(), m["content-encoding"].as_str()),
            (Some("application/json"), Some("utf-8"))
        );
    }

    #[test]
    fn hidden_arguments_stay_in_the_body_only() {
        let m = message(&Task::new("t", vec![json!("token-123")]).hidden(), "i", "o");
        assert_eq!(
            (m["headers"]["argsrepr"].as_str(), m["headers"]["kwargsrepr"].as_str()),
            (Some("(hidden)"), Some("(hidden)"))
        );
        assert_eq!(body_of(&m)[0], json!(["token-123"]));
    }

    #[test]
    fn rust_worker_jobs_are_routed_to_its_own_list() {
        let task = Task::new("mulearn_rs.t", vec![json!(1)]);
        assert_eq!(task.queue, QUEUE);
        let rust = task.for_rust_worker();
        assert_eq!(rust.queue, RUST_QUEUE);
        let m = message(&rust, "i", "o");
        assert_eq!(m["properties"]["delivery_info"], json!({"exchange": "", "routing_key": "mulearn-rs"}));
        assert_eq!(body_of(&m)[0], json!([1]));
    }

    #[test]
    fn display_copies_are_capped() {
        let m = message(&Task::new("t", vec![json!("x".repeat(5000))]), "i", "o");
        assert_eq!(m["headers"]["argsrepr"].as_str().unwrap().chars().count(), REPR_MAX);
    }

    #[tokio::test]
    async fn without_a_broker_sending_fails_and_hand_off_is_quiet() {
        let broker = Broker::connect(None).await.unwrap();
        assert!(matches!(broker.send(&Task::new("t", vec![])).await, Err(SendError::NotConfigured)));
        broker.hand_off(Task::new("t", vec![]), "test");
    }

    #[tokio::test]
    async fn one_hand_off_holds_one_slot_for_all_its_tasks() {
        let broker = Broker::connect(None).await.unwrap();
        broker.hand_off_all(Vec::new(), "test");
        assert_eq!(broker.pending.available_permits(), MAX_PENDING, "nothing to queue takes no slot");
        broker.hand_off_all(vec![Task::new("a", vec![]), Task::new("b", vec![]), Task::new("c", vec![])], "test");
        assert_eq!(broker.pending.available_permits(), MAX_PENDING - 1);
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        assert_eq!(broker.pending.available_permits(), MAX_PENDING, "the slot is given back");
        let held = broker.pending.clone().acquire_many_owned(MAX_PENDING as u32).await.unwrap();
        broker.hand_off_all(vec![Task::new("d", vec![])], "test");
        assert_eq!(broker.pending.available_permits(), 0, "dropped while every slot is taken");
        drop(held);
    }
}
