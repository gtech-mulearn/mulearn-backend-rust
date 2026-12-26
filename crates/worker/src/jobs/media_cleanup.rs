//! `media_cleanup`, every 30 minutes (Django `mu_celery/media_cleanup.py`):
//! removes the images nothing uses any more.
//!
//! 1. Uploads never finished or never saved on a record pass their
//!    `expires_at`: `PENDING`, `READY` and `FAILED` assets become
//!    `DELETING`, in one statement.
//! 2. `DELETING` assets that no attachment uses go to the media worker,
//!    [`BATCH`] keys a call and at most [`MAX_BATCHES`] calls a run
//!    ([`MediaWorker::batch_delete`]), oldest change first. Only the rows of
//!    the keys it reports handled are removed, by one statement a batch that
//!    checks each row again. A worker that cannot be reached, refuses or
//!    answers nonsense ends the run with nothing more removed; the next run
//!    tries again.
//!
//! `MEDIA_CLEANUP_DRY_RUN` (default true) and `run <job> --dry-run` only
//! count and log, calling nothing. Without the `MEDIA_*` settings the job
//! logs and does nothing. It stays off until it joins
//! `MULEARN_RS_WORKER_SCHEDULE`.

use std::time::Duration;

use chrono::NaiveDateTime;
use platform::Core;
use platform::media_worker::{BATCH_DELETE_MAX, MediaWorker};
use platform::sql::query_in;
use platform::time::now_micros;
use sqlx::MySqlPool;

use super::authserver::Remote;
use super::sweep::{Counts, Mode};
use crate::registry::JobError;

/// Keys one worker call names (Django `BATCH_SIZE`).
pub const BATCH: usize = BATCH_DELETE_MAX;
/// Worker calls one run makes at most (Django `MAX_BATCHES_PER_RUN`), so at
/// most 2000 objects a run.
pub const MAX_BATCHES: usize = 20;
/// Keys a dry run logs for each batch.
pub const LOGGED_KEYS: usize = 20;

/// The job: one exclusive run, no retry (the next slot tries again).
#[derive(Default)]
pub struct MediaCleanup;

impl Remote for MediaCleanup {
    const NAME: &'static str = "mu_celery.media_cleanup.media_cleanup";
    const DEADLINE: Duration = Duration::from_mins(15);
    const DRY_RUN: bool = true;

    async fn sweep(&self, core: &Core) -> Result<Counts, JobError> {
        cleanup(core, mode(core.settings.media_cleanup_dry_run), now_micros()).await
    }

    async fn rehearse(&self, core: &Core) -> Result<Counts, JobError> {
        cleanup(core, Mode::DryRun, now_micros()).await
    }
}

/// The mode `MEDIA_CLEANUP_DRY_RUN` asks for.
///
/// ```
/// use worker::jobs::media_cleanup::mode;
/// use worker::jobs::sweep::Mode;
/// assert_eq!((mode(true), mode(false)), (Mode::DryRun, Mode::Apply));
/// ```
pub fn mode(dry_run: bool) -> Mode {
    if dry_run { Mode::DryRun } else { Mode::Apply }
}

/// One run at `now`, or in a dry run only its counts.
///
/// # Errors
/// A database error. A failing worker is counted (`unavailable`), as
/// Django logs it and returns.
pub async fn cleanup(core: &Core, mode: Mode, now: NaiveDateTime) -> Result<Counts, JobError> {
    let Some(worker) = core.media_worker.as_deref() else {
        tracing::warn!("media cleanup skipped: the MEDIA_* settings are not set");
        return Ok(Counts::default());
    };
    let dry = mode == Mode::DryRun;
    let mut counts = Counts::default();
    counts.add(if dry { "would_expire" } else { "expired" }, expire(&core.pool, now, dry).await?);
    purge(&core.pool, worker, dry, &mut counts).await?;
    tracing::info!(dry_run = dry, %counts, "media cleanup done");
    Ok(counts)
}

/// Step 1: unfinished uploads past `expires_at` become `DELETING` (the
/// statement locks the rows it changes), or are counted.
async fn expire(pool: &MySqlPool, now: NaiveDateTime, dry: bool) -> sqlx::Result<u64> {
    if dry {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM media_asset WHERE status IN ('PENDING', 'READY', 'FAILED') AND expires_at < ?",
        )
        .bind(now)
        .fetch_one(pool)
        .await?;
        return Ok(n.unsigned_abs());
    }
    let done = sqlx::query(
        "UPDATE media_asset SET status = 'DELETING', updated_at = ?
         WHERE status IN ('PENDING', 'READY', 'FAILED') AND expires_at < ?",
    )
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// An asset step 2 may remove.
#[derive(sqlx::FromRow)]
struct Doomed {
    id: String,
    storage_key: String,
    updated_at: NaiveDateTime,
}

/// Step 2, batch by batch: in a dry run the batch is counted and its first
/// keys logged; otherwise the worker deletes the objects and the confirmed
/// rows go.
async fn purge(pool: &MySqlPool, worker: &MediaWorker, dry: bool, counts: &mut Counts) -> Result<(), JobError> {
    counts.add(if dry { "would_delete" } else { "deleted" }, 0_u64);
    let mut after: Option<(NaiveDateTime, String)> = None;
    for _ in 0..MAX_BATCHES {
        let batch = next_batch(pool, after.as_ref()).await?;
        let Some(last) = batch.last() else { break };
        after = Some((last.updated_at, last.id.clone()));
        if dry {
            counts.add("would_delete", batch.len());
            let keys: Vec<&str> = batch.iter().take(LOGGED_KEYS).map(|a| a.storage_key.as_str()).collect();
            tracing::info!(keys = %keys.join(", "), "media cleanup (dry run) would delete");
            continue;
        }
        let (ids, keys): (Vec<String>, Vec<String>) = batch.into_iter().map(|a| (a.id, a.storage_key)).unzip();
        let handled = match worker.batch_delete(&keys, &ids).await {
            Ok(handled) => handled,
            Err(error) => {
                tracing::error!(%error, "media cleanup stopped");
                counts.add("unavailable", 1_u64);
                break;
            }
        };
        let confirmed: Vec<&str> =
            ids.iter().zip(&keys).filter(|(_, key)| handled.contains(*key)).map(|(id, _)| id.as_str()).collect();
        counts.add("deleted", remove(pool, &confirmed).await?);
    }
    Ok(())
}

/// The next [`BATCH`] unattached `DELETING` assets after `after` in
/// `(updated_at, id)` order (Django excludes the ids seen so far; a keyset
/// finds the same rows without a growing list).
async fn next_batch(pool: &MySqlPool, after: Option<&(NaiveDateTime, String)>) -> sqlx::Result<Vec<Doomed>> {
    sqlx::query_as(
        "SELECT a.id, a.storage_key, a.updated_at FROM media_asset a
         WHERE a.status = 'DELETING'
           AND NOT EXISTS (SELECT 1 FROM media_attachment t WHERE t.media_id = a.id)
           AND (? IS NULL OR (a.updated_at, a.id) > (?, ?))
         ORDER BY a.updated_at, a.id
         LIMIT ?",
    )
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1.as_str()))
    .bind(BATCH as u64)
    .fetch_all(pool)
    .await
}

/// Removes the confirmed rows `ids` that are still `DELETING` and
/// unattached. The one statement locks each row it removes and checks it
/// again under that lock, so a row attached or changed meanwhile stays.
async fn remove(pool: &MySqlPool, ids: &[&str]) -> sqlx::Result<u64> {
    if ids.is_empty() {
        return Ok(0);
    }
    let sql = "DELETE FROM media_asset a WHERE a.id IN ({ids}) AND a.status = 'DELETING'
               AND NOT EXISTS (SELECT 1 FROM media_attachment t WHERE t.media_id = a.id)";
    Ok(query_in(sql, &[], ids).execute(pool).await?.rows_affected())
}
