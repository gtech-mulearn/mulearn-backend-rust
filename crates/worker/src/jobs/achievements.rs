//! The bulk achievement check: Django's `bulk_check_and_issue_achievements`
//! (mu_celery/achievement_tasks.py:527-587), queued by `bulk-claim/`
//! (`achievements::bulk_claim`) for this worker. Not scheduled.
//!
//! Django took any date range, ran overlapping copies and evaluated each
//! user alone (W5-CEL-3). Here the range is at most
//! [`achievements::bulk_claim::MAX_DAYS`] days (checked again here, as a
//! message may come from elsewhere), one run at a time (`EXCLUSIVE`), and
//! the users go in batches of [`BATCH`], each one transaction that locks
//! its users' rows and checks them with a fixed number of queries
//! ([`achievements::sync`]). A failed run is tried again 3 times, a minute
//! apart, as Django's; issuing is idempotent.

use std::time::Duration;

use achievements::bulk_claim::{TASK, span};
use achievements::{facts, sync};
use anyhow::anyhow;
use chrono::NaiveDate;
use platform::Core;
use serde::Deserialize;

use super::sweep::Counts;
use crate::registry::{Ctx, Job, JobError, Retry};

/// Users checked per transaction.
pub const BATCH: usize = 200;

/// `bulk_check_and_issue_achievements(date_from_str, date_to_str,
/// performed_by_id=None)`.
#[derive(Default)]
pub struct BulkCheck;

/// The job's arguments.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BulkArgs {
    /// First day, `YYYY-MM-DD`.
    pub date_from_str: String,
    /// Last day, `YYYY-MM-DD`.
    pub date_to_str: String,
    /// Who issues (`created_by`); none for the users themselves.
    #[serde(default)]
    pub performed_by_id: Option<String>,
}

/// A date as Python 3.10's `date.fromisoformat` reads one: `YYYY-MM-DD`.
///
/// ```
/// use worker::jobs::achievements::iso_date;
/// assert_eq!(iso_date("2026-01-05").unwrap().to_string(), "2026-01-05");
/// assert!(iso_date("2026-1-5").is_none() && iso_date("2026-01-05T00:00").is_none() && iso_date("").is_none());
/// ```
pub fn iso_date(text: &str) -> Option<NaiveDate> {
    (text.len() == 10).then(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()).flatten()
}

impl Job for BulkCheck {
    const NAME: &'static str = TASK;
    const PARAMS: &'static [&'static str] = &["date_from_str", "date_to_str", "performed_by_id"];
    const DEADLINE: Duration = Duration::from_mins(30);
    const RETRY: Retry = Retry::times(3, Duration::from_secs(60));
    const EXCLUSIVE: bool = true;
    type Args = BulkArgs;

    async fn run(&self, ctx: &Ctx, args: BulkArgs) -> Result<(), JobError> {
        let counts = check(&ctx.core, &args).await?;
        tracing::info!(job = TASK, %counts, "bulk achievement check done");
        Ok(())
    }
}

/// Checks every user active in the range and issues what each is owed.
///
/// # Errors
/// A range or actor the job does not take (not retried), or a failed query.
pub async fn check(core: &Core, args: &BulkArgs) -> Result<Counts, JobError> {
    let (Some(from), Some(to)) = (iso_date(&args.date_from_str), iso_date(&args.date_to_str)) else {
        return Err(JobError::fail(anyhow!(achievements::bulk_claim::BAD_DATE)));
    };
    span(from, to).map_err(|text| JobError::fail(anyhow!(text)))?;
    let mut conn = core.pool.acquire().await?;
    if let Some(by) = &args.performed_by_id {
        let known: Option<String> =
            sqlx::query_scalar("SELECT id FROM `user` WHERE id = ?").bind(by).fetch_optional(&mut *conn).await?;
        if known.is_none() {
            return Err(JobError::fail(anyhow!("performed_by_id names no account")));
        }
    }
    let users = sync::active_users(&mut conn, from, to).await?;
    let rules = facts::active_rules(&mut conn).await?;
    drop(conn);
    let mut counts = Counts::default();
    counts.add("users", users.len());
    for chunk in users.chunks(BATCH) {
        let mut tx = core.pool.begin().await?;
        platform::db::lock_users(&mut tx, chunk).await?;
        let ids: Vec<&str> = chunk.iter().map(String::as_str).collect();
        let issued = sync::issue_eligible(&mut tx, &ids, &rules, args.performed_by_id.as_deref()).await?;
        tx.commit().await?;
        counts.add("issued", issued);
    }
    Ok(counts)
}
