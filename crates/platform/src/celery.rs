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
//! The wave 5 Rust worker reads its own list, [`RUST_QUEUE`], in the same
//! message format (discovery D Q2). Routing is by task name, as Django's
//! `CELERY_TASK_ROUTES` routes: a `mulearn_rs.*` job always goes there, a
//! Django task name only while `MULEARN_RS_WORKER_TASKS` lists it
//! ([`Broker::queue_for`]); every other task stays on [`QUEUE`]. A task
//! moves to Rust by joining that list and Django's routes in one deploy.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use redis::aio::ConnectionManager;
use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;

/// The queue every `mu_celery` task uses (no `task_routes` in Django's settings).
pub const QUEUE: &str = "celery";

/// The list the wave 5 Rust worker consumes (discovery D, Q2: "Rust on its
/// own list").
pub const RUST_QUEUE: &str = "mulearn-rs";

/// The prefix of jobs only the Rust worker runs, which always go to
/// [`RUST_QUEUE`].
pub const RUST_PREFIX: &str = "mulearn_rs.";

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
    /// The list its name routes it to without `MULEARN_RS_WORKER_TASKS`:
    /// [`RUST_QUEUE`] for a `mulearn_rs.*` job, else [`QUEUE`]. The broker
    /// decides the list it is pushed onto ([`Broker::queue_for`]).
    pub queue: &'static str,
}

impl Task {
    /// A call with positional arguments only.
    ///
    /// ```
    /// use platform::celery::{QUEUE, RUST_QUEUE, Task};
    /// assert_eq!(Task::new("mulearn_rs.vouchers.send_voucher_mail", vec![]).queue, RUST_QUEUE);
    /// assert_eq!(Task::new("mu_celery.task.send_email", vec![]).queue, QUEUE);
    /// ```
    #[must_use]
    pub fn new(name: &'static str, args: Vec<Value>) -> Self {
        let queue = if name.starts_with(RUST_PREFIX) { RUST_QUEUE } else { QUEUE };
        Self { name, args, kwargs: Map::new(), hide_args: false, queue }
    }

    /// The same call, addressed to [`RUST_QUEUE`] whatever its name: for
    /// the messages the worker writes onto its own list (scheduled runs,
    /// follow-up work). Producers never need it: the broker routes by name
    /// ([`Broker::queue_for`]).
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
    rust_tasks: Arc<[String]>,
}

impl std::fmt::Debug for Broker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Broker").field(&self.conn.is_some()).finish()
    }
}

impl Broker {
    /// Connects to `url`, routing the Django task names `rust_tasks` to the
    /// Rust worker. An unreachable broker is logged and left out; a
    /// malformed URL is an error.
    pub async fn connect(url: Option<&str>, rust_tasks: &[String]) -> anyhow::Result<Self> {
        let pending = Arc::new(Semaphore::new(MAX_PENDING));
        let rust_tasks: Arc<[String]> = rust_tasks.into();
        let Some(url) = url else { return Ok(Self { conn: None, pending, rust_tasks }) };
        let client = redis::Client::open(url)?;
        let conn = match ConnectionManager::new(client).await {
            Ok(conn) => Some(conn),
            Err(err) => {
                tracing::warn!(error = %err, "Celery broker unreachable; queued work will fail");
                None
            }
        };
        Ok(Self { conn, pending, rust_tasks })
    }

    /// The list `task` is pushed onto: [`RUST_QUEUE`] for a `mulearn_rs.*`
    /// job or a Django task the Rust worker serves (`MULEARN_RS_WORKER_TASKS`),
    /// else [`QUEUE`].
    pub fn queue_for(&self, task: &Task) -> &'static str {
        if task.queue == RUST_QUEUE || self.rust_tasks.iter().any(|t| t == task.name) { RUST_QUEUE } else { QUEUE }
    }

    /// The connection, for tests that read the queue.
    pub fn connection(&self) -> Option<ConnectionManager> {
        self.conn.clone()
    }

    /// Queues `task` and returns its id.
    pub async fn send(&self, task: &Task) -> Result<String, SendError> {
        let mut conn = self.conn.clone().ok_or(SendError::NotConfigured)?;
        let id = uuid::Uuid::new_v4().to_string();
        let queue = self.queue_for(task);
        let message = message_on(task, queue, &id, &origin()).to_string();
        let mut cmd = redis::cmd("LPUSH");
        cmd.arg(queue).arg(message);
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
/// message protocol 2), as `task.delay()` writes it, for the list its name
/// routes it to ([`Task::queue`]).
pub fn message(task: &Task, id: &str, origin: &str) -> Value {
    message_on(task, task.queue, id, origin)
}

/// [`message`] for the list `queue`.
fn message_on(task: &Task, queue: &str, id: &str, origin: &str) -> Value {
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
            "delivery_info": {"exchange": "", "routing_key": queue},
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
#[path = "celery_tests.rs"]
mod tests;
