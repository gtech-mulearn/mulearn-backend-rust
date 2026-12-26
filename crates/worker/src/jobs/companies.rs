//! Job posting expiry: Django's `expire_stale_jobs`
//! (mu_celery/company_tasks.py), daily at 00:30 UTC, which no worker ever
//! imported (W5-CEL-5). The listings already hide a posting past its
//! `expires_at` ([`platform::jobs::LISTED`]); this job closes it for good.
//!
//! Django saved each posting, then wrote its note in a separate autocommit,
//! so a crash between the two lost the note for good (W5-CEL-19); here the
//! status change and the note are one transaction.

use std::time::Duration;

use chrono::NaiveDateTime;
use platform::db::LOCK_CHUNK;
use platform::sql::{Arg, execute, fetch_in};
use platform::time::whole_second;

use super::mentors::notify_each;
use super::sweep::{Run, Sweep, recent};
use crate::registry::JobError;

/// `expire_stale_jobs`: an Active, undeleted posting whose `expires_at` has
/// passed becomes Expired (`updated_at` set), and its author is told when
/// the expiry is recent.
#[derive(Default)]
pub struct StaleJobs;

impl Sweep for StaleJobs {
    const NAME: &'static str = "mu_celery.company_tasks.expire_stale_jobs";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let due: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM company_jobs WHERE status = 'Active' AND is_deleted = 0 AND expires_at < ? ORDER BY id",
        )
        .bind(run.now)
        .fetch_all(&mut *run.tx)
        .await?;
        if due.is_empty() {
            return Ok(());
        }
        let mut expired: Vec<(String, String, Option<String>, NaiveDateTime)> = Vec::new();
        for chunk in due.chunks(LOCK_CHUNK) {
            expired.extend(
                fetch_in::<(String, String, Option<String>, NaiveDateTime), _>(
                    &mut *run.tx,
                    "SELECT id, title, created_by, expires_at FROM company_jobs WHERE status = 'Active' \
                     AND is_deleted = 0 AND expires_at < ? AND id IN ({ids}) ORDER BY id FOR UPDATE",
                    &[Arg::Time(run.now)],
                    chunk,
                )
                .await?,
            );
        }
        for chunk in expired.chunks(LOCK_CHUNK) {
            let mut args = vec![Arg::Time(whole_second(run.now))];
            args.extend(chunk.iter().map(|(id, ..)| Arg::Str(id.clone())));
            let sql = format!(
                "UPDATE company_jobs SET status = 'Expired', updated_at = ? WHERE id IN ({})",
                platform::sql::marks(chunk.len())
            );
            execute(&mut run.tx, sql, args).await?;
        }
        run.counts.add("expired", expired.len());
        let texts: Vec<(&str, String)> = expired
            .iter()
            .filter(|(.., at)| recent(*at, run.now))
            .filter_map(|(_, title, author, _)| {
                let text = format!("Your job posting \"{title}\" has expired. Repost or extend it to keep it visible.");
                author.as_deref().map(|a| (a, text))
            })
            .collect();
        if texts.is_empty() {
            run.counts.add("quiet", expired.len());
            return Ok(());
        }
        let system = run.system_user().await?;
        notify_each(run, "Job Posting Expired", &texts, &system, expired.len()).await
    }
}
