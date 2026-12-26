//! Event status by the clock: Django's `transition_event_statuses_task`
//! (mu_celery/event_cron.py, api/management/commands/transition_event_statuses.py),
//! daily at 00:35 UTC, which no worker ever imported (W5-CEL-5).
//!
//! A live event that has ended becomes completed, and one that has started
//! becomes ongoing, as [`events::dash::status::terminal`] decides it for a
//! published event. Django moved published to ongoing, then ongoing to
//! completed, in the same run; here the completed step runs first and takes
//! published events too. The result is the same: the table's check keeps an
//! event's end after its start, so an ended event has always started (job
//! parity, seeds 1 and 2).

use std::time::Duration;

use events::dash::status::{COMPLETED, ONGOING, PUBLISHED};

use super::sweep::{Run, Sweep};
use crate::registry::JobError;

/// `transition_event_statuses_task`.
#[derive(Default)]
pub struct EventStatuses;

impl Sweep for EventStatuses {
    const NAME: &'static str = "mu_celery.event_cron.transition_event_statuses_task";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let done = sqlx::query(
            "UPDATE events SET status = ?, updated_at = ? \
             WHERE status IN (?, ?) AND end_datetime <= ? AND deleted_at IS NULL",
        )
        .bind(COMPLETED)
        .bind(run.now)
        .bind(PUBLISHED)
        .bind(ONGOING)
        .bind(run.now)
        .execute(&mut *run.tx)
        .await?;
        run.counts.add("completed", done.rows_affected());
        let done = sqlx::query(
            "UPDATE events SET status = ?, updated_at = ? WHERE status = ? AND start_datetime <= ? AND deleted_at IS NULL",
        )
        .bind(ONGOING)
        .bind(run.now)
        .bind(PUBLISHED)
        .bind(run.now)
        .execute(&mut *run.tx)
        .await?;
        run.counts.add("ongoing", done.rows_affected());
        Ok(())
    }
}
