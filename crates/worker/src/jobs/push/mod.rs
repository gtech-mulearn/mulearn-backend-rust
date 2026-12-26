//! The push family (`mu_celery/push_tasks.py`, jobs #3-#7): activity
//! pushes, the hourly engagement run and its chunks, and campaigns.
//!
//! Every send goes through [`deliver`] (Django's `api/push/sender.deliver`)
//! and [`policy`]. The settings are the `push_config` rows over the code
//! defaults, read through `notify::push::config::store` (Django kept them
//! five minutes in its cache; here each chunk reads them). Waits are due
//! entries on the worker's own queue (`ctx.queue.enqueue`): a spent send
//! budget, a quiet-hours deferral (rounded up, W5-CEL-7) and the next
//! chunk.

pub mod activity;
pub mod campaign;
pub mod deliver;
pub mod engine;
pub mod policy;

#[cfg(test)]
pub(crate) mod fake_fcm;
#[cfg(test)]
pub(crate) mod test_rows;

use std::sync::Arc;

use chrono::{DateTime, Utc};
use platform::Core;
use platform::celery::Task;
use platform::fcm::Fcm;
use serde_json::Value;
use tokio::sync::OnceCell;

use crate::registry::{Ctx, JobError, Registry};
use crate::schedule::{Entry, Every};

/// The FCM client the push jobs share, made on first use from the
/// settings (its access token is kept between sends).
pub type SharedFcm = Arc<OnceCell<Arc<Fcm>>>;

/// The client in `cell`, made from `core`'s settings the first time.
pub async fn fcm(cell: &SharedFcm, core: &Core) -> Arc<Fcm> {
    Arc::clone(cell.get_or_init(|| async { Arc::new(Fcm::new(&core.settings, core.http.clone())) }).await)
}

/// Adds the push jobs, sharing one FCM client.
///
/// # Errors
/// A name is already taken.
pub fn add(registry: &mut Registry) -> anyhow::Result<()> {
    let fcm = SharedFcm::default();
    registry
        .add(activity::SendActivityPush { fcm: Arc::clone(&fcm) })?
        .add(engine::RunEngagement)?
        .add(engine::EngagementChunk { fcm: Arc::clone(&fcm) })?
        .add(campaign::DispatchDueCampaigns)?
        .add(campaign::SendCampaignChunk { fcm })?;
    Ok(())
}

/// The beat entries of the family: `run_engagement` hourly at :05 and
/// `dispatch_due_campaigns` every minute (`CELERY_BEAT_SCHEDULE`).
pub const SCHEDULE: [Entry; 2] = [
    Entry { job: engine::RUN_ENGAGEMENT, every: Every::Hourly { minute: 5 } },
    Entry { job: campaign::DISPATCH, every: Every::Minutes(1) },
];

/// The engine's settings, `{"global", "rules", "types"}` (`get_config`).
///
/// # Errors
/// The query fails.
pub async fn config(core: &Core) -> Result<Value, JobError> {
    let mut conn = core.pool.acquire().await?;
    let rows = notify::push::config::store::load(&mut conn, &[], false).await?;
    Ok(notify::push::config::store::answer(&rows, core.settings.push_configured))
}

/// Python's `int(value)` of a setting: a number (floats cut toward zero)
/// or digits in text, else `default`.
pub fn int(value: &Value, default: i64) -> i64 {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(default),
        Value::String(s) => s.trim().parse().unwrap_or(default),
        Value::Bool(b) => i64::from(*b),
        _ => default,
    }
}

/// `_chunk_size`: `global.chunk_size`, at least 50.
pub fn chunk_size(global: &Value) -> usize {
    usize::try_from(int(&global["chunk_size"], 1000).max(50)).unwrap_or(1000)
}

/// Queues `task` on the worker's own list, at `eta` when given.
///
/// # Errors
/// Redis fails.
pub async fn requeue(ctx: &Ctx, task: Task, eta: Option<DateTime<Utc>>) -> Result<(), JobError> {
    ctx.queue.enqueue(&task.for_rust_worker(), eta).await.map(drop).map_err(JobError::retry)
}

/// `now + seconds`.
pub fn after(now: DateTime<Utc>, seconds: i64) -> DateTime<Utc> {
    now + chrono::Duration::seconds(seconds)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn settings_read_as_python_ints() {
        assert_eq!(
            (int(&json!(7), 1), int(&json!(7.9), 1), int(&json!(" 12 "), 1), int(&json!("x"), 1)),
            (7, 7, 12, 1)
        );
        assert_eq!((int(&json!(true), 0), int(&Value::Null, 3)), (1, 3));
        assert_eq!(
            (chunk_size(&json!({"chunk_size": 10})), chunk_size(&json!({"chunk_size": 700})), chunk_size(&json!({}))),
            (50, 700, 1000)
        );
        let t = Utc::now();
        assert_eq!(after(t, 5) - t, chrono::Duration::seconds(5));
    }

    #[test]
    fn the_schedule_names_the_family_s_jobs() {
        let mut r = Registry::default();
        add(&mut r).unwrap();
        r.check(&SCHEDULE).unwrap();
        assert_eq!(SCHEDULE[0].every, Every::Hourly { minute: 5 });
        assert_eq!(SCHEDULE[1].every, Every::Minutes(1));
    }
}
