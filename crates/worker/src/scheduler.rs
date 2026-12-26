//! The scheduler: Celery beat inside the worker (discovery D Q3, §6.3).
//!
//! Every instance may run one; one leads. The leader holds the MySQL lock
//! [`lock::SCHEDULER`] on a connection of its own, checks every tick that
//! it still holds it, and when it lost it (the connection broke) it drops
//! out and competes again. At each tick the leader reads every entry's last
//! recorded slot in one `MGET` and applies [`decide`] (W5-CEL-20).
//!
//! A slot runs exactly once across instances and restarts: running it is one
//! Lua script that claims `sched:<job>:<slot>` with `SET NX` and a TTL
//! ([`claim_ttl`]), and only when the claim succeeds queues the job (a
//! message with no arguments, through the consumer like any other) and
//! records the slot in `sched:<job>:last` (seconds since 1970). The claim
//! and the queueing cannot be separated by a crash, and a second leader
//! during a failover finds the slot claimed.

use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::celery::Task;
use redis::aio::ConnectionManager;
use sqlx::MySqlPool;

use crate::Clock;
use crate::lock::{self, Held};
use crate::ops;
use crate::queue::message_for;
use crate::schedule::{Decision, Entry, claim_ttl, decide, slot_id};
use crate::stop::Stop;

/// How often the leader looks at the schedule.
pub const TICK: Duration = Duration::from_secs(5);

/// How often an instance that does not lead tries to.
pub const RETRY: Duration = Duration::from_secs(10);

/// Claims a slot; when the claim is new, queues the job. Records the slot
/// as the job's last either way, unless a later one is recorded.
/// KEYS: claim, last, queue. ARGV: claimed by, TTL, slot (s), message.
const CLAIM: &str = r"
local claimed = redis.call('SET', KEYS[1], ARGV[1], 'NX', 'EX', ARGV[2])
if tonumber(ARGV[3]) > tonumber(redis.call('GET', KEYS[2]) or '0') then
  redis.call('SET', KEYS[2], ARGV[3])
end
if claimed then
  redis.call('LPUSH', KEYS[3], ARGV[4])
  return 1
end
return 0";

/// Records a slot as the job's last unless a later one is. KEYS: last.
/// ARGV: slot (s).
const SEED: &str = r"
if tonumber(ARGV[1]) > tonumber(redis.call('GET', KEYS[1]) or '0') then
  redis.call('SET', KEYS[1], ARGV[1])
end
return 0";

/// One instance's scheduler.
pub struct Scheduler {
    /// The entries, already checked against the registry.
    pub entries: Vec<Entry>,
    /// The broker.
    pub redis: ConnectionManager,
    /// For the leader lock.
    pub pool: MySqlPool,
    /// The list scheduled jobs are queued on.
    pub queue: String,
    /// This instance's name (the claim's value).
    pub name: String,
    /// The leader lock's name ([`lock::SCHEDULER`]; tests use their own).
    pub lock: String,
    /// Prefix of the `sched:` keys (empty; tests use their own).
    pub prefix: String,
    /// The pause between two ticks of the leader.
    pub tick: Duration,
    /// The pause between two tries to lead.
    pub retry: Duration,
    /// The time.
    pub clock: Clock,
}

impl Scheduler {
    /// Competes for the lead and schedules while leading, until `stop`.
    pub async fn run(self, mut stop: Stop) {
        let mut held: Option<Held> = None;
        loop {
            let pause = if let Some(lead) = held.as_mut() {
                if lead.is_held().await {
                    if let Err(err) = self.tick((self.clock)()).await {
                        tracing::warn!(error = %err, "schedule tick failed");
                    }
                    self.tick
                } else {
                    tracing::warn!("scheduler lock lost; competing again");
                    held = None;
                    ops::leader(false);
                    self.retry
                }
            } else {
                match lock::try_lock(&self.pool, &self.lock).await {
                    Ok(Some(lead)) => {
                        tracing::info!(entries = self.entries.len(), "scheduler leading");
                        held = Some(lead);
                        ops::leader(true);
                        Duration::ZERO
                    }
                    Ok(None) => self.retry,
                    Err(err) => {
                        tracing::warn!(error = %err, "scheduler lock not taken");
                        self.retry
                    }
                }
            };
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                () = stop.wait() => break,
            }
        }
        if let Some(lead) = held {
            lead.release().await;
            ops::leader(false);
        }
    }

    /// The `sched:` key of `job` ending in `tail`.
    fn key(&self, job: &str, tail: &str) -> String {
        format!("{}sched:{job}:{tail}", self.prefix)
    }

    /// Applies [`decide`] to every entry at `now`; answers how many slots it
    /// queued. Only the leader calls it, but it is safe from any number of
    /// instances at once.
    pub async fn tick(&self, now: DateTime<Utc>) -> redis::RedisResult<usize> {
        if self.entries.is_empty() {
            return Ok(0);
        }
        let mut conn = self.redis.clone();
        let lasts_keys: Vec<String> = self.entries.iter().map(|e| self.key(e.job, "last")).collect();
        let lasts: Vec<Option<i64>> = redis::cmd("MGET").arg(&lasts_keys).query_async(&mut conn).await?;
        let mut queued = 0;
        for ((entry, last_key), last) in self.entries.iter().zip(&lasts_keys).zip(lasts) {
            let last = last.and_then(|s| DateTime::from_timestamp(s, 0));
            match decide(entry.every, now, last) {
                Decision::Skip => {}
                Decision::Seed(slot) => {
                    redis::cmd("EVAL")
                        .arg(SEED)
                        .arg(1)
                        .arg(last_key)
                        .arg(slot.timestamp())
                        .query_async::<i64>(&mut conn)
                        .await?;
                }
                Decision::Run(slot) => {
                    let id = uuid::Uuid::new_v4().to_string();
                    let raw = message_for(&Task::new(entry.job, Vec::new()).for_rust_worker(), &id, None);
                    let claimed: i64 = redis::cmd("EVAL")
                        .arg(CLAIM)
                        .arg(3)
                        .arg(self.key(entry.job, &slot_id(slot)))
                        .arg(last_key)
                        .arg(&self.queue)
                        .arg(&self.name)
                        .arg(claim_ttl(entry.every))
                        .arg(slot.timestamp())
                        .arg(raw)
                        .query_async(&mut conn)
                        .await?;
                    if claimed == 1 {
                        queued += 1;
                        ops::scheduled(entry.job);
                        tracing::info!(task = entry.job, request_id = %id, slot = %slot_id(slot), "scheduled job queued");
                    }
                }
            }
        }
        Ok(queued)
    }
}

#[cfg(test)]
#[path = "scheduler_tests.rs"]
mod tests;
