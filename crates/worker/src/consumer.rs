//! The consumer: Celery's worker loop for the Rust queue (discovery D Q2),
//! with the acknowledgement after the handler instead of before it.
//!
//! Each message is moved (`BLMOVE`) from the queue into this instance's
//! processing list and removed from there only when its handler is done:
//! delivery is at least once, and a crash leaves the message in the
//! processing list, which the next start of an instance with the same name
//! returns to the queue ([`Queue::recover`]). Then, per message:
//! - refused by [`message::decode`] (W5-CEL-2): logged by id and name and
//!   dropped;
//! - expired: dropped;
//! - not due yet: moved to the due entries ([`crate::due`]);
//! - no handler: logged by id and name only, **never the arguments**
//!   (W5-CEL-1), and dropped;
//! - arguments that do not bind: dropped;
//! - otherwise run on its own task under the job's deadline (W5-CEL-11); a
//!   failure that may be retried becomes a due entry ([`Message::retried`]).
//!
//! A stop takes no new message, lets running handlers finish until the
//! drain time passes, cancels the rest and returns their messages to the
//! queue.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::TimeDelta;
use platform::Core;
use redis::aio::ConnectionManager;
use redis::{Direction, RedisResult};
use serde_json::{Map, Value};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinHandle, JoinSet};
use tracing::Instrument as _;

use crate::Clock;
use crate::lock;
use crate::message::{self, Message, Refused, printable};
use crate::ops::{self, Outcome, UNKNOWN};
use crate::queue::{Keys, Queue};
use crate::registry::{ArgsRefused, Ctx, Dispatch, JobError, Registry};
use crate::stop::Stop;

/// How long one `BLMOVE` waits for a message, in seconds; a stop is noticed
/// within this time.
pub const POLL_SECS: f64 = 1.0;

/// One worker instance's consumer.
pub struct Consumer {
    /// The handlers.
    pub registry: Arc<Registry>,
    /// The list operations.
    pub queue: Queue,
    /// A connection used only for `BLMOVE`, which blocks it.
    pub blocking: ConnectionManager,
    /// What handlers get in their [`Ctx`].
    pub core: Core,
    /// Handlers that run at once.
    pub concurrency: usize,
    /// How long a stop waits for running handlers.
    pub drain: Duration,
    /// The time.
    pub clock: Clock,
}

impl Consumer {
    /// Returns what an earlier run left, then consumes until `stop`, then
    /// drains.
    pub async fn run(self, mut stop: Stop) -> anyhow::Result<()> {
        let returned = self.queue.recover().await?;
        if returned > 0 {
            tracing::warn!(returned, "messages an earlier run left unfinished were returned to the queue");
        }
        let runner =
            Arc::new(Runner { registry: self.registry, queue: self.queue.clone(), core: self.core, clock: self.clock });
        let slots = Arc::new(Semaphore::new(self.concurrency));
        let mut running = JoinSet::new();
        let mut blocking = self.blocking;
        loop {
            while running.try_join_next().is_some() {}
            let permit = tokio::select! {
                biased;
                () = stop.wait() => break,
                permit = Arc::clone(&slots).acquire_owned() => permit?,
            };
            // Not raced against the stop: a message the server moves after
            // the stop is then still returned by the `recover` below.
            match fetch(&mut blocking, self.queue.keys()).await {
                Ok(Some(_)) if stop.is_raised() => break,
                Ok(Some(raw)) => drop(running.spawn(Arc::clone(&runner).handle(raw, permit))),
                Ok(None) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "broker unavailable; retrying");
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_secs(1)) => {}
                        () = stop.wait() => break,
                    }
                }
            }
        }
        drain(running, self.drain).await;
        let returned = self.queue.recover().await?;
        tracing::info!(returned, "consumer stopped");
        Ok(())
    }
}

/// Moves the next message into the processing list, waiting up to
/// [`POLL_SECS`].
async fn fetch(conn: &mut ConnectionManager, keys: &Keys) -> RedisResult<Option<Vec<u8>>> {
    redis::cmd("BLMOVE")
        .arg(&keys.queue)
        .arg(&keys.processing)
        .arg(Direction::Right)
        .arg(Direction::Left)
        .arg(POLL_SECS)
        .query_async(conn)
        .await
}

/// Waits for running handlers until `limit`, then cancels the rest; their
/// messages stay in the processing list.
async fn drain(mut running: JoinSet<()>, limit: Duration) {
    let all = async { while running.join_next().await.is_some() {} };
    let finished = tokio::time::timeout(limit, all).await.is_ok();
    if !finished {
        tracing::warn!(unfinished = running.len(), "drain time passed; unfinished messages go back to the queue");
        running.shutdown().await;
    }
}

/// A spawned run, cancelled when dropped: at its deadline, or when the
/// drain cancels the message's task.
struct AbortOnDrop(JoinHandle<Result<(), JobError>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How one attempt ended.
enum Ran {
    Done,
    /// An exclusive job whose lock another run holds.
    Skipped,
    Failed {
        retry: bool,
        why: String,
    },
}

/// What every message's task shares.
struct Runner {
    registry: Arc<Registry>,
    queue: Queue,
    core: Core,
    clock: Clock,
}

impl Runner {
    /// Takes one message from the processing list to its end.
    async fn handle(self: Arc<Self>, raw: Vec<u8>, _slot: OwnedSemaphorePermit) {
        let message = match message::decode(raw) {
            Ok(message) => message,
            Err(refused) => return self.refuse(refused).await,
        };
        let now = (self.clock)();
        let span = tracing::info_span!("job", request_id = printable(&message.id), task = printable(&message.task));
        async {
            let label = self.registry.get(&message.task).map_or(UNKNOWN, |(name, _)| name);
            if message.is_expired(now) {
                tracing::warn!("expired message dropped");
                ops::dropped(label, "expired");
                return self.ack(message.raw.as_bytes()).await;
            }
            if let Some(eta) = message.eta.filter(|_| !message.is_due(now)) {
                ops::outcome(label, Outcome::Held);
                return self.hold(message.raw.as_bytes(), &message.raw, eta).await;
            }
            let Some((name, job)) = self.registry.get(&message.task) else {
                tracing::warn!("unregistered task dropped");
                ops::dropped(UNKNOWN, "unknown_task");
                return self.ack(message.raw.as_bytes()).await;
            };
            self.run(name, Arc::clone(job), message).await;
        }
        .instrument(span)
        .await;
    }

    /// Logs a refused message by id and name, counts it and drops it.
    async fn refuse(&self, refused: Refused) {
        let id = refused.id.as_deref().map_or("-", printable);
        let task = refused.task.as_deref().map_or("-", printable);
        tracing::warn!(request_id = id, task, reason = %refused.why, "message refused and dropped");
        let label = refused.task.as_deref().and_then(|t| self.registry.get(t)).map_or(UNKNOWN, |(name, _)| name);
        ops::dropped(label, refused.why.reason());
        self.ack(&refused.raw).await;
    }

    /// Runs a registered task and settles its message.
    async fn run(&self, name: &'static str, job: Arc<dyn Dispatch>, mut message: Message) {
        let ctx = Ctx {
            core: self.core.clone(),
            task_id: message.id.clone(),
            retries: message.retries,
            queue: self.queue.clone(),
        };
        let (args, kwargs) = (std::mem::take(&mut message.args), std::mem::take(&mut message.kwargs));
        let started = Instant::now();
        let ran = match self.attempt(name, &job, ctx, args, kwargs).await {
            Ok(ran) => ran,
            Err(refused) => {
                tracing::warn!(reason = %refused, "arguments refused; message dropped");
                ops::dropped(name, "bad_args");
                return self.ack(message.raw.as_bytes()).await;
            }
        };
        let elapsed = started.elapsed();
        match ran {
            Ran::Skipped => {
                tracing::info!("another run holds the job's lock; message dropped");
                ops::dropped(name, "running");
                self.ack(message.raw.as_bytes()).await;
            }
            Ran::Done => {
                ops::job_seconds(name, elapsed);
                ops::outcome(name, Outcome::Processed);
                tracing::info!(ms = elapsed.as_millis(), "job done");
                self.ack(message.raw.as_bytes()).await;
            }
            Ran::Failed { retry, why } => {
                ops::job_seconds(name, elapsed);
                if let Some(delay) = job.retry().after(message.retries).filter(|_| retry) {
                    let at = (self.clock)() + TimeDelta::from_std(delay).unwrap_or(TimeDelta::days(1));
                    tracing::warn!(error = %why, next = message.retries + 1, "job failed; retrying");
                    ops::outcome(name, Outcome::Retried);
                    self.hold(message.raw.as_bytes(), &message.retried(at), at).await;
                } else {
                    tracing::error!(error = %why, "job failed");
                    ops::outcome(name, Outcome::Failed);
                    self.ack(message.raw.as_bytes()).await;
                }
            }
        }
    }

    /// Binds the arguments, takes the job's lock when it is exclusive, and
    /// runs it on its own task under its deadline.
    async fn attempt(
        &self,
        name: &'static str,
        job: &Arc<dyn Dispatch>,
        ctx: Ctx,
        args: Vec<Value>,
        kwargs: Map<String, Value>,
    ) -> Result<Ran, ArgsRefused> {
        let run = job.start(ctx, args, kwargs)?;
        let held = if job.exclusive() {
            match lock::try_lock(&self.core.pool, &lock::job_lock(name)).await {
                Ok(Some(held)) => Some(held),
                Ok(None) => return Ok(Ran::Skipped),
                Err(err) => return Ok(Ran::Failed { retry: true, why: format!("job lock not taken: {err}") }),
            }
        } else {
            None
        };
        let mut spawned = AbortOnDrop(tokio::spawn(run));
        let ran = match tokio::time::timeout(job.deadline(), &mut spawned.0).await {
            Ok(Ok(Ok(()))) => Ran::Done,
            Ok(Ok(Err(err))) => Ran::Failed { retry: err.retryable(), why: err.to_string() },
            Ok(Err(err)) if err.is_panic() => Ran::Failed { retry: false, why: "handler panicked".to_owned() },
            Ok(Err(_)) => Ran::Failed { retry: true, why: "handler cancelled".to_owned() },
            Err(_) => Ran::Failed { retry: true, why: "deadline passed".to_owned() },
        };
        drop(spawned);
        if let Some(held) = held {
            held.release().await;
        }
        Ok(ran)
    }

    /// Acknowledges; a failure leaves the message to the next start.
    async fn ack(&self, raw: &[u8]) {
        if let Err(err) = self.queue.ack(raw).await {
            tracing::error!(error = %err, "acknowledgement failed; the message runs again after the next start");
        }
    }

    /// Replaces the processing message with a due entry.
    async fn hold(&self, ack: &[u8], due: &str, at: chrono::DateTime<chrono::Utc>) {
        if let Err(err) = self.queue.hold(ack, due, at).await {
            tracing::error!(error = %err, "due entry not written; the message runs again after the next start");
        }
    }
}

#[cfg(test)]
#[path = "consumer_tests.rs"]
mod tests;
