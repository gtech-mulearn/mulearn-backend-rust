//! Delayed work as due entries (W5-CEL-7, -8; discovery D Q6).
//!
//! Celery holds a message with an `eta` (a `countdown`, an `eta`, a retry)
//! in the worker's memory, unacknowledged; kombu hands it out again after
//! its one-hour visibility timeout, so a ten-hour quiet-hours deferral came
//! back ten times (W5-CEL-8). Here nothing waits in memory: the consumer
//! moves such a message into the queue's sorted set of due entries, scored
//! by its time ([`score`]), and the [`Mover`] of every instance pushes the
//! entries whose time has come back onto the list, where they run next. No
//! visibility timeout applies.

use std::time::Duration;

use chrono::{DateTime, Utc};
use redis::RedisResult;

use crate::Clock;
use crate::ops;
use crate::queue::Queue;
use crate::stop::Stop;

/// Entries moved by one call of [`move_due`].
pub const BATCH: usize = 100;

/// How often the [`Mover`] looks for due entries.
pub const EVERY: Duration = Duration::from_secs(1);

/// The score of a due entry: its time in milliseconds since 1970, exact
/// in Redis's doubles for the next 280,000 years.
///
/// ```
/// let t = chrono::DateTime::parse_from_rfc3339("2026-12-26T10:00:00.25Z").unwrap().to_utc();
/// assert_eq!(worker::due::score(t), 1_798_279_200_250);
/// ```
pub fn score(at: DateTime<Utc>) -> i64 {
    at.timestamp_millis()
}

/// Moves up to `limit` entries due by `now` from the due set to the end of
/// the queue the consumer takes from next, atomically; answers how many.
const MOVE: &str = r"
local due = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1], 'LIMIT', 0, ARGV[2])
for _, m in ipairs(due) do
  redis.call('ZREM', KEYS[1], m)
  redis.call('RPUSH', KEYS[2], m)
end
return #due";

/// One [`MOVE`] call on `queue`.
pub async fn move_due(queue: &Queue, now: DateTime<Utc>, limit: usize) -> RedisResult<usize> {
    let keys = queue.keys();
    let mut conn = queue.connection();
    redis::cmd("EVAL")
        .arg(MOVE)
        .arg(2)
        .arg(&keys.due)
        .arg(&keys.queue)
        .arg(score(now))
        .arg(limit)
        .query_async(&mut conn)
        .await
}

/// Moves due entries back to the queue every [`EVERY`] and samples the
/// queue gauges. Every instance runs one; the moves are atomic.
pub struct Mover {
    /// The queue.
    pub queue: Queue,
    /// The time.
    pub clock: Clock,
    /// The pause between two rounds.
    pub every: Duration,
}

impl Mover {
    /// Runs until `stop`.
    pub async fn run(self, mut stop: Stop) {
        loop {
            if let Err(err) = self.round().await {
                tracing::warn!(error = %err, "due entries not moved");
            }
            tokio::select! {
                () = tokio::time::sleep(self.every) => {}
                () = stop.wait() => return,
            }
        }
    }

    /// Moves every due entry, in batches, then samples the gauges.
    pub async fn round(&self) -> RedisResult<usize> {
        let mut moved = 0;
        loop {
            let n = move_due(&self.queue, (self.clock)(), BATCH).await?;
            moved += n;
            if n < BATCH {
                break;
            }
        }
        let (waiting, due, running) = self.queue.lengths().await?;
        ops::gauges(waiting, due, running);
        Ok(moved)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::TimeDelta;

    use super::*;
    use crate::testing::Env;

    #[tokio::test]
    async fn due_entries_move_in_batches_ahead_of_the_backlog_and_later_ones_stay() {
        let Some(env) = Env::new().await else { return };
        let keys = env.keys("w");
        let now = Utc::now();
        let mut conn = env.redis.clone();
        let mut pipe = redis::pipe();
        for i in 0..150 {
            pipe.zadd(&keys.due, format!("due-{i}"), score(now - TimeDelta::seconds(1)) - i).ignore();
        }
        pipe.zadd(&keys.due, "at-now", score(now)).ignore();
        pipe.zadd(&keys.due, "later", score(now + TimeDelta::milliseconds(1))).ignore();
        pipe.lpush(&keys.queue, "waiting").ignore();
        pipe.query_async::<()>(&mut conn).await.unwrap();
        let mover = Mover { queue: env.queue("w"), clock: Arc::new(move || now), every: EVERY };
        assert_eq!(mover.round().await.unwrap(), 151, "two batches");
        let left: Vec<String> =
            redis::cmd("ZRANGE").arg(&keys.due).arg(0).arg(-1).query_async(&mut conn).await.unwrap();
        assert_eq!(left, ["later"]);
        let queued: Vec<String> =
            redis::cmd("LRANGE").arg(&keys.queue).arg(0).arg(-1).query_async(&mut conn).await.unwrap();
        assert_eq!((queued.len(), queued[0].as_str()), (152, "waiting"), "moved entries run before the backlog");
        assert_eq!(mover.round().await.unwrap(), 0);
        env.cleanup().await;
    }
}
