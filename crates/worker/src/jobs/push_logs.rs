//! Push delivery log retention: Django's `purge_push_logs`
//! (mu_celery/push_tasks.py:180-192), daily at 01:40 UTC.
//!
//! Rows older than [`RETENTION_DAYS`] go in batches of [`BATCH`], each its
//! own statement and commit, so the first run's backlog never holds one
//! long transaction. A dry run only counts them.

use std::time::Duration;

use chrono::TimeDelta;

use super::sweep::{Mode, Run, Sweep};
use crate::registry::JobError;

/// Django's `LOG_RETENTION_DAYS`.
pub const RETENTION_DAYS: i64 = 90;
/// Rows per delete (Django's 5000 ids at a time).
pub const BATCH: u64 = 5000;

/// `purge_push_logs`.
#[derive(Default)]
pub struct PurgePushLogs;

impl Sweep for PurgePushLogs {
    const NAME: &'static str = "mu_celery.push_tasks.purge_push_logs";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let cutoff = run.now - TimeDelta::days(RETENTION_DAYS);
        if run.mode == Mode::DryRun {
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM push_delivery_log WHERE created_at < ?")
                .bind(cutoff)
                .fetch_one(&mut *run.tx)
                .await?;
            run.counts.add("purged", n);
            return Ok(());
        }
        loop {
            let done = sqlx::query("DELETE FROM push_delivery_log WHERE created_at < ? ORDER BY created_at LIMIT ?")
                .bind(cutoff)
                .bind(BATCH)
                .execute(&run.core.pool)
                .await?;
            run.counts.add("purged", done.rows_affected());
            if done.rows_affected() < BATCH {
                return Ok(());
            }
        }
    }
}
