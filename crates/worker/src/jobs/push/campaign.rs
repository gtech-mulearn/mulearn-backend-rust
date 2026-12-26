//! Campaigns: `dispatch_due_campaigns` (job #6, every minute) and
//! `send_campaign_chunk(campaign_id, after)` (job #7).
//!
//! The dispatcher starts each scheduled campaign whose time has come
//! (`start_campaign`: `notify`'s `Step::Send`, then the first chunk), and
//! logs the start as `PUSH_CAMPAIGN_SEND` for whoever scheduled it, marked
//! `{"scheduled": true}`, as Send now logs it (Django PR #3538). Each start
//! and its log row share a transaction: when the log cannot be written the
//! campaign stays `scheduled`, is tried again next minute, and the other
//! campaigns go on. A
//! chunk sends to the next `chunk_size` people of the audience after the
//! cursor `after`, adds to the counts, and queues the next chunk two
//! seconds later on the worker's list; the last chunk marks the campaign
//! `sent`.
//!
//! W5-CEL-9: Django kept the next chunk in a worker's memory (a
//! countdown), so a restart stopped a campaign in `sending` for good. Here
//! the next chunk is a due entry in Redis, each chunk stamps the campaign's
//! `updated_at` (its heartbeat), and the dispatcher resumes a `sending`
//! campaign idle for [`STALL_MINUTES`]: it claims it by moving the
//! heartbeat, then restarts after the last person a delivery row says was
//! sent to (the cursor), so nobody is sent to twice (each person's row is
//! unique under `CAMPAIGN:<id>`). No column is added: the heartbeat is
//! `updated_at` and the cursor is read from `push_delivery_log`.

use std::time::Duration;

use chrono::Utc;
use notify::push::campaigns::{ENTITY, audience, step};
use notify::team::audit::record;
use platform::celery::Task;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::deliver::{Message, Options, Plan, deliver};
use super::policy::{Checks, Source};
use super::{SharedFcm, after, chunk_size, config, fcm, requeue};
use crate::registry::{Ctx, Job, JobError, NoArgs, Retry};

/// The dispatcher's task name.
pub const DISPATCH: &str = "mu_celery.push_tasks.dispatch_due_campaigns";

/// Minutes without a heartbeat after which a `sending` campaign resumes.
pub const STALL_MINUTES: i64 = 10;

/// Seconds between chunks (Django's countdown).
pub const CHUNK_GAP: i64 = 2;

/// The dispatcher.
pub struct DispatchDueCampaigns;

impl Job for DispatchDueCampaigns {
    const NAME: &'static str = DISPATCH;
    const PARAMS: &'static [&'static str] = &[];
    const DEADLINE: Duration = Duration::from_secs(50);
    const RETRY: Retry = Retry::NEVER;
    const EXCLUSIVE: bool = true;
    type Args = NoArgs;

    async fn run(&self, ctx: &Ctx, _: NoArgs) -> Result<(), JobError> {
        let pool = &ctx.core.pool;
        let now = Utc::now().naive_utc();
        let due: Vec<Due> = sqlx::query_as(
            "SELECT id, created_by, target_count, title FROM push_campaign \
             WHERE status = 'scheduled' AND scheduled_at <= ? ORDER BY scheduled_at",
        )
        .bind(now)
        .fetch_all(pool)
        .await?;
        for campaign in &due {
            let started = match start(ctx, campaign).await {
                Ok(started) => started,
                Err(err) => {
                    tracing::error!(campaign = %campaign.id, error = %err, "push: a scheduled campaign could not start");
                    continue;
                }
            };
            if started && let Err(err) = requeue(ctx, step::first_chunk(&campaign.id), None).await {
                // Left `sending`: the stall check below resumes it later.
                tracing::error!(campaign = %campaign.id, error = %err, "push: a started campaign was not queued");
            }
        }
        let cutoff = now - chrono::Duration::minutes(STALL_MINUTES);
        let stalled: Vec<String> =
            sqlx::query_scalar("SELECT id FROM push_campaign WHERE status = 'sending' AND updated_at < ?")
                .bind(cutoff)
                .fetch_all(pool)
                .await?;
        for id in stalled {
            let claimed = sqlx::query(
                "UPDATE push_campaign SET updated_at = ? WHERE id = ? AND status = 'sending' AND updated_at < ?",
            )
            .bind(now)
            .bind(&id)
            .bind(cutoff)
            .execute(pool)
            .await?;
            if claimed.rows_affected() == 1 {
                let cursor = cursor(pool, &id).await?;
                tracing::warn!(campaign = %id, "push: resuming a stalled campaign");
                requeue(ctx, chunk(&id, cursor.as_deref()), None).await?;
            }
        }
        Ok(())
    }
}

/// A scheduled campaign whose time has come.
#[derive(sqlx::FromRow)]
pub struct Due {
    /// `push_campaign.id`.
    pub id: String,
    /// Who scheduled it, if the account still exists.
    pub created_by: Option<String>,
    /// The audience size counted when it was saved.
    pub target_count: i32,
    /// Its title, for the log row.
    pub title: String,
}

/// Starts `c` and logs the start for its creator, in one transaction;
/// whether it started (another run may have started or cancelled it).
///
/// # Errors
/// The database fails, the log row included; nothing is kept then.
pub async fn start(ctx: &Ctx, c: &Due) -> Result<bool, JobError> {
    let mut tx = ctx.core.pool.begin().await?;
    if !step::Step::Send.apply(&mut tx, &c.id).await? {
        return Ok(false);
    }
    if let Some(actor) = c.created_by.as_deref() {
        let roles = ctx.core.permissions.roles(actor).await?;
        let mut scheduled = Map::new();
        scheduled.insert("scheduled".into(), Value::Bool(true));
        let spec = step::Step::Send.spec(actor, &roles, c.target_count, &c.title, Some(scheduled));
        record(&mut tx, spec, ENTITY, &c.id).await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// The last person campaign `id` was sent to (or failed for), by user id.
///
/// # Errors
/// The query fails.
pub async fn cursor(pool: &sqlx::MySqlPool, id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT MAX(user_id) FROM push_delivery_log WHERE campaign_id = ? AND status IN ('sent', 'failed')",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

/// The chunk task of campaign `id` after `after`.
pub fn chunk(id: &str, after: Option<&str>) -> Task {
    Task::new(step::CHUNK_TASK, vec![json!(id), json!(after)])
}

/// The chunk job.
pub struct SendCampaignChunk {
    /// The shared FCM client.
    pub fcm: SharedFcm,
}

/// Its arguments.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkArgs {
    /// `push_campaign.id`.
    pub campaign_id: String,
    /// The last user id of the previous chunk.
    pub after: Option<String>,
}

/// The campaign columns a chunk reads.
#[derive(sqlx::FromRow)]
struct Campaign {
    title: String,
    body: String,
    route: Option<String>,
    audience: String,
    respect_quiet_hours: bool,
}

impl Job for SendCampaignChunk {
    const NAME: &'static str = step::CHUNK_TASK;
    const PARAMS: &'static [&'static str] = &["campaign_id", "after"];
    const DEADLINE: Duration = Duration::from_secs(300);
    const RETRY: Retry = Retry::times(3, Duration::from_secs(60));
    type Args = ChunkArgs;

    async fn run(&self, ctx: &Ctx, args: ChunkArgs) -> Result<(), JobError> {
        let pool = &ctx.core.pool;
        let now = Utc::now();
        let found: Option<Campaign> = sqlx::query_as(
            "SELECT title, body, route, CAST(audience AS CHAR) AS audience, respect_quiet_hours FROM push_campaign \
             WHERE id = ? AND status = 'sending'",
        )
        .bind(&args.campaign_id)
        .fetch_optional(pool)
        .await?;
        let Some(c) = found else { return Ok(()) }; // cancelled, finished or gone
        let id = args.campaign_id.as_str();
        sqlx::query("UPDATE push_campaign SET updated_at = ? WHERE id = ? AND status = 'sending'")
            .bind(now.naive_utc())
            .bind(id)
            .execute(pool)
            .await?;
        let config = config(&ctx.core).await?;
        let size = chunk_size(&config["global"]);
        let stored: Value = serde_json::from_str(&c.audience).unwrap_or(Value::Null);
        let people = if let Ok(a) = audience::validate(&stored) {
            audience::next_chunk(&mut *pool.acquire().await?, &a, args.after.as_deref(), size).await?
        } else {
            tracing::error!(campaign = %id, "push: a campaign with a bad audience ends");
            Vec::new()
        };
        if !people.is_empty() {
            let message = Message { title: c.title, body: c.body, route: c.route, data: Map::default(), variant: None };
            let key = format!("CAMPAIGN:{id}");
            let plans =
                people.iter().map(|u| Plan { user: u.clone(), message: message.clone(), key: key.clone() }).collect();
            let checks =
                Checks { category: None, respect_quiet_hours: c.respect_quiet_hours, defer_in_quiet_hours: false };
            let opts = Options { source: Source::Campaign, kind: "CAMPAIGN", campaign_id: Some(id), checks };
            let fcm = fcm(&self.fcm, &ctx.core).await;
            let done = deliver(&ctx.core, &fcm, &config, plans, &opts, now).await?;
            if let Next::Wait(secs) = next(&people, size, done.retry_after) {
                return requeue(ctx, chunk(id, args.after.as_deref()), Some(after(now, secs))).await;
            }
            sqlx::query(
                "UPDATE push_campaign SET sent_count = sent_count + ?, failed_count = failed_count + ?, \
                 skipped_count = skipped_count + ? WHERE id = ?",
            )
            .bind(done.sent)
            .bind(done.failed)
            .bind(done.skipped_total())
            .bind(id)
            .execute(pool)
            .await?;
        }
        if let Next::Chunk(last) = next(&people, size, 0) {
            return requeue(ctx, chunk(id, Some(last)), Some(after(now, CHUNK_GAP))).await;
        }
        sqlx::query("UPDATE push_campaign SET status = 'sent', sent_at = ? WHERE id = ? AND status = 'sending'")
            .bind(Utc::now().naive_utc())
            .bind(id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

/// What follows a chunk.
#[derive(Debug, PartialEq, Eq)]
pub enum Next<'a> {
    /// The send budget was spent: the same chunk after this many seconds.
    Wait(i64),
    /// A full chunk: the next one, after this user id.
    Chunk(&'a str),
    /// A short chunk: the campaign is sent.
    Done,
}

/// What follows a chunk of `people` (of at most `size`) whose delivery
/// asked to wait `retry_after` seconds (0: it did not).
pub fn next(people: &[String], size: usize, retry_after: i64) -> Next<'_> {
    if retry_after > 0 {
        return Next::Wait(retry_after);
    }
    match people.last() {
        Some(last) if people.len() == size => Next::Chunk(last),
        _ => Next::Done,
    }
}

#[cfg(test)]
#[path = "campaign_tests.rs"]
mod tests;
