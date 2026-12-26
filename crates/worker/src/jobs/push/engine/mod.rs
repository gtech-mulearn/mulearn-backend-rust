//! The engagement engine (Django's `api/push/engine.py`), run by
//! `run_engagement` (job #4) and `engagement_chunk` (job #5) of
//! `mu_celery/push_tasks.py`.
//!
//! 1. `run_engagement` (hourly) pages through the users with an active
//!    device (keyset, `chunk_size` each) and queues one chunk task per
//!    page, five seconds apart, on the worker's own list.
//! 2. `engagement_chunk` runs each enabled rule as one set-based query for
//!    the whole chunk ([`facts::candidates_for`]), keeps each user's best
//!    candidate ([`select::select`]), gives it a rotated copy version
//!    ([`variants::apply_variants`]) and hands the chunk to
//!    [`deliver`](super::deliver::deliver), which applies preferences,
//!    quiet hours and caps. A spent send budget re-queues the same chunk.
//!
//! Non-urgent rules only consider users whose stable nudge hour is their
//! local hour now, so each run touches about a tenth of learners; urgent
//! ones (a meeting or event about to start) consider everyone.

pub mod facts;
pub mod rules;
pub mod select;
pub mod variants;

#[cfg(test)]
mod test_world;

use std::time::Duration;

use chrono::{DateTime, NaiveDateTime, Timelike, Utc};
use platform::Core;
use platform::celery::Task;
use serde::Deserialize;
use serde_json::{Value, json};

use super::deliver::{Options, Plan, deliver};
use super::policy::{Checks, Source};
use super::{SharedFcm, after, chunk_size, config, fcm, requeue};
use crate::registry::{Ctx, Job, JobError, NoArgs, Retry};

/// The hourly task's name.
pub const RUN_ENGAGEMENT: &str = "mu_celery.push_tasks.run_engagement";
/// The chunk task's name.
pub const CHUNK: &str = "mu_celery.push_tasks.engagement_chunk";
/// Seconds between the chunks of one run (Django's `countdown=n * 5`).
pub const CHUNK_GAP: i64 = 5;

/// `run_engagement`.
pub struct RunEngagement;

impl Job for RunEngagement {
    const NAME: &'static str = RUN_ENGAGEMENT;
    const PARAMS: &'static [&'static str] = &[];
    const DEADLINE: Duration = Duration::from_secs(300);
    const RETRY: Retry = Retry::NEVER;
    const EXCLUSIVE: bool = true;
    type Args = NoArgs;

    async fn run(&self, ctx: &Ctx, _: NoArgs) -> Result<(), JobError> {
        let config = config(&ctx.core).await?;
        if stopped(&config["global"]) {
            return Ok(());
        }
        let queued = queue_chunks(ctx, chunk_size(&config["global"]), Utc::now()).await?;
        tracing::info!(chunks = queued, "push: engagement queued its chunks");
        Ok(())
    }
}

/// Whether `global.kill_switch` stops the run.
pub fn stopped(global: &Value) -> bool {
    platform::py::truthy(&global["kill_switch"])
}

/// Queues one chunk task per page of `size` users with an active device,
/// page `n` due `n * 5` seconds after `now` (the first at once); the number
/// queued.
///
/// # Errors
/// The database or Redis fails.
pub async fn queue_chunks(ctx: &Ctx, size: usize, now: DateTime<Utc>) -> Result<usize, JobError> {
    let now_iso = iso(now);
    let limit = i64::try_from(size.max(1)).unwrap_or(i64::MAX);
    let (mut last, mut n) = (None::<String>, 0);
    loop {
        let page: Vec<String> = match &last {
            None => sqlx::query_scalar(
                "SELECT DISTINCT user_id FROM user_push_device WHERE is_active = 1 ORDER BY user_id LIMIT ?",
            )
            .bind(limit),
            Some(after) => sqlx::query_scalar(
                "SELECT DISTINCT user_id FROM user_push_device WHERE is_active = 1 AND user_id > ? ORDER BY user_id LIMIT ?",
            )
            .bind(after.clone())
            .bind(limit),
        }
        .fetch_all(&ctx.core.pool)
        .await?;
        let Some(tail) = page.last().cloned() else { break };
        let eta = (n > 0).then(|| after(now, CHUNK_GAP * i64::try_from(n).unwrap_or(i64::MAX)));
        let short = page.len() < size;
        requeue(ctx, chunk_task(&page, &now_iso), eta).await?;
        (last, n) = (Some(tail), n + 1);
        if short {
            break;
        }
    }
    Ok(n)
}

/// The chunk task of `user_ids` for the run at `now_iso`.
pub fn chunk_task(user_ids: &[String], now_iso: &str) -> Task {
    Task::new(CHUNK, vec![json!(user_ids), json!(now_iso)])
}

/// Python's `datetime.isoformat()` of a UTC time:
/// `2026-12-26T10:05:00.123456+00:00`, the fraction left out when zero.
pub fn iso(t: DateTime<Utc>) -> String {
    let micros = t.nanosecond() / 1000 % 1_000_000;
    let fraction = if micros == 0 { String::new() } else { format!(".{micros:06}") };
    format!("{}{fraction}+00:00", t.format("%Y-%m-%dT%H:%M:%S"))
}

/// `datetime.fromisoformat` of a run's time: with or without a fraction,
/// `T` or a space, an offset, `Z` or none (read as UTC).
pub fn parse_iso(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim().replacen(' ', "T", 1);
    if let Ok(t) = DateTime::parse_from_rfc3339(&text) {
        return Some(t.with_timezone(&Utc));
    }
    NaiveDateTime::parse_from_str(&text, "%Y-%m-%dT%H:%M:%S%.f").ok().map(|t| t.and_utc())
}

/// `engagement_chunk`.
pub struct EngagementChunk {
    /// The shared FCM client.
    pub fcm: SharedFcm,
}

/// Its arguments.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkArgs {
    /// The users.
    pub user_ids: Vec<String>,
    /// The run's time, ISO 8601.
    pub now_iso: String,
}

/// How an engagement push is delivered: no category, quiet hours skip it.
pub const OPTIONS: Options<'static> = Options {
    source: Source::Engagement,
    kind: "ENGAGEMENT",
    campaign_id: None,
    checks: Checks { category: None, respect_quiet_hours: true, defer_in_quiet_hours: false },
};

impl Job for EngagementChunk {
    const NAME: &'static str = CHUNK;
    const PARAMS: &'static [&'static str] = &["user_ids", "now_iso"];
    const DEADLINE: Duration = Duration::from_secs(300);
    const RETRY: Retry = Retry::times(3, Duration::from_secs(60));
    type Args = ChunkArgs;

    async fn run(&self, ctx: &Ctx, args: ChunkArgs) -> Result<(), JobError> {
        let Some(now) = parse_iso(&args.now_iso) else {
            return Err(JobError::fail(anyhow::anyhow!("engagement_chunk: now_iso is not an ISO 8601 time")));
        };
        let config = config(&ctx.core).await?;
        let plans = plan(&ctx.core, &config, &args.user_ids, now, &mut variants::random_index).await?;
        if plans.is_empty() {
            return Ok(());
        }
        let fcm = fcm(&self.fcm, &ctx.core).await;
        let done = deliver(&ctx.core, &fcm, &config, plans, &OPTIONS, now).await?;
        if done.retry_after > 0 {
            let task = chunk_task(&args.user_ids, &args.now_iso);
            requeue(ctx, task, Some(after(Utc::now(), done.retry_after))).await?;
        }
        Ok(())
    }
}

/// One chunk's sends at `now`: each user's chosen nudge with a rotated
/// copy version (`pick(n)` chooses among `n` versions).
///
/// # Errors
/// A query fails.
pub async fn plan(
    core: &Core,
    config: &Value,
    users: &[String],
    now: DateTime<Utc>,
    pick: &mut (impl FnMut(usize) -> usize + Send),
) -> Result<Vec<Plan>, JobError> {
    let mut conn = core.pool.acquire().await?;
    let (found, history) = facts::candidates_for(&mut conn, users, now, config).await?;
    let mut chosen = select::select(found, &history, config, now);
    if chosen.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = chosen.keys().cloned().collect();
    let recent = variants::recent_variant_keys(&mut conn, &ids, now, variants::ROTATION_LOOKBACK_DAYS).await?;
    variants::apply_variants(&mut chosen, config, &recent, pick);
    Ok(chosen.into_iter().map(|(user, c)| Plan { user, message: c.message, key: c.dedupe_key }).collect())
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
