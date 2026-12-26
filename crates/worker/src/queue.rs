//! The worker's keys on the broker and the list operations on them.
//!
//! | Key | Type | Holds |
//! |---|---|---|
//! | `<queue>` (`mulearn-rs`) | list | messages to run: producers `LPUSH`, the consumer takes from the right |
//! | `<queue>:processing:<worker>` | list | the messages one worker instance is running ([`Queue::ack`] removes one) |
//! | `<queue>:due` | sorted set | messages not to run before their score, milliseconds since 1970 ([`crate::due`]) |
//!
//! kombu's own keys (`unacked`, `unacked_index`, `unacked_mutex`,
//! `_kombu.binding.*`, the priority lists `<queue>\x06\x16<n>`) are never
//! read or written: the Python worker keeps using them while it runs.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use platform::celery::{Task, message};
use redis::aio::ConnectionManager;
use redis::{Direction, RedisResult};
use serde_json::Value;

use crate::due;
use crate::message::isoformat;

/// The keys of one worker instance on one queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    /// The list consumed.
    pub queue: String,
    /// This instance's in-flight list.
    pub processing: String,
    /// The due entries of the queue.
    pub due: String,
}

impl Keys {
    /// The keys of `worker` on `queue`.
    ///
    /// ```
    /// let k = worker::queue::Keys::new("mulearn-rs", "main");
    /// assert_eq!((k.queue.as_str(), k.processing.as_str(), k.due.as_str()), ("mulearn-rs", "mulearn-rs:processing:main", "mulearn-rs:due"));
    /// ```
    pub fn new(queue: &str, worker: &str) -> Self {
        Self {
            queue: queue.to_owned(),
            processing: format!("{queue}:processing:{worker}"),
            due: format!("{queue}:due"),
        }
    }
}

/// The list operations of one worker instance. Cheap to clone.
#[derive(Clone)]
pub struct Queue {
    conn: ConnectionManager,
    keys: Arc<Keys>,
}

impl std::fmt::Debug for Queue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Queue").field(&self.keys).finish()
    }
}

/// `gen<pid>@mulearn-worker`, the `origin` header of what the worker queues.
fn origin() -> String {
    format!("gen{}@mulearn-worker", std::process::id())
}

/// The message for `task` with `id`, not to run before `eta` when set: what
/// `task.apply_async(eta=...)` writes.
pub fn message_for(task: &Task, id: &str, eta: Option<DateTime<Utc>>) -> String {
    let mut m = message(task, id, &origin());
    if let Some(eta) = eta {
        m["headers"]["eta"] = Value::String(isoformat(eta));
    }
    m.to_string()
}

impl Queue {
    /// The operations on `keys` over `conn`.
    pub fn new(conn: ConnectionManager, keys: Keys) -> Self {
        Self { conn, keys: Arc::new(keys) }
    }

    /// The keys.
    pub fn keys(&self) -> &Keys {
        &self.keys
    }

    /// The connection, for the scheduler and the probes.
    pub(crate) fn connection(&self) -> ConnectionManager {
        self.conn.clone()
    }

    /// Acknowledges a message: removes it from the processing list.
    pub async fn ack(&self, raw: &[u8]) -> RedisResult<()> {
        let mut conn = self.conn.clone();
        redis::cmd("LREM").arg(&self.keys.processing).arg(1).arg(raw).query_async::<i64>(&mut conn).await.map(drop)
    }

    /// Replaces the processing message `ack` with the due entry `due` at
    /// `at`, in one transaction: a held eta or a retry is never lost and
    /// never doubled.
    pub async fn hold(&self, ack: &[u8], due: &str, at: DateTime<Utc>) -> RedisResult<()> {
        let mut conn = self.conn.clone();
        redis::pipe()
            .atomic()
            .zadd(&self.keys.due, due, due::score(at))
            .ignore()
            .lrem(&self.keys.processing, 1, ack)
            .ignore()
            .query_async::<()>(&mut conn)
            .await
    }

    /// Returns every message of this instance's processing list to the
    /// queue, at the end the consumer takes from next, oldest first. Runs at
    /// start (what a crash left) and after a stop drained. Answers how many.
    pub async fn recover(&self) -> RedisResult<usize> {
        let mut conn = self.conn.clone();
        let mut returned = 0;
        loop {
            let moved: Option<Vec<u8>> = redis::cmd("LMOVE")
                .arg(&self.keys.processing)
                .arg(&self.keys.queue)
                .arg(Direction::Left)
                .arg(Direction::Right)
                .query_async(&mut conn)
                .await?;
            if moved.is_none() {
                return Ok(returned);
            }
            returned += 1;
        }
    }

    /// Queues `task` for this worker, as a due entry when `eta` is later
    /// than now; answers its id. Handlers use it for follow-up work (the
    /// push family's deferrals, W5-CEL-7, -8).
    pub async fn enqueue(&self, task: &Task, eta: Option<DateTime<Utc>>) -> RedisResult<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let raw = message_for(task, &id, eta);
        let mut conn = self.conn.clone();
        let mut cmd = match eta.filter(|eta| *eta > Utc::now()) {
            Some(at) => redis::cmd("ZADD").arg(&self.keys.due).arg(due::score(at)).clone(),
            None => redis::cmd("LPUSH").arg(&self.keys.queue).clone(),
        };
        cmd.arg(raw).query_async::<i64>(&mut conn).await?;
        Ok(id)
    }

    /// Messages waiting in the queue, due entries, and messages this
    /// instance is running.
    pub async fn lengths(&self) -> RedisResult<(u64, u64, u64)> {
        let mut conn = self.conn.clone();
        redis::pipe()
            .llen(&self.keys.queue)
            .zcard(&self.keys.due)
            .llen(&self.keys.processing)
            .query_async(&mut conn)
            .await
    }
}
