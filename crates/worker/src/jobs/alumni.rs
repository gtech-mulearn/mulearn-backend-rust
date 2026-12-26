//! College alumni flags: Django's `update_alumni_status_cron`
//! (mu_celery/alumni_cron.py), daily at 00:15 UTC. Two `UPDATE`s, one each
//! way, as Django's two `QuerySet.update` calls.

use std::time::Duration;

use super::sweep::{Run, Sweep};
use crate::registry::JobError;

/// `update_alumni_status_cron`, daily: a link to a College with a
/// four-digit graduation year becomes alumni once that year is before the
/// current UTC year, and stops being alumni from it on. The year compares
/// as text, as Django compared it.
#[derive(Default)]
pub struct Alumni;

/// The links the job judges, over `user_organization_link l`.
const COLLEGE_LINK: &str = "l.org_id IN (SELECT o.id FROM organization o WHERE o.org_type = 'College') \
     AND l.graduation_year REGEXP '^[0-9]{4}$'";

impl Sweep for Alumni {
    const NAME: &'static str = "mu_celery.alumni_cron.update_alumni_status_cron";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let year = chrono::Datelike::year(&run.now).to_string();
        let alumni = format!(
            "UPDATE user_organization_link l SET l.is_alumni = 1 WHERE {COLLEGE_LINK} \
             AND l.graduation_year < ? AND (l.is_alumni = 0 OR l.is_alumni IS NULL)"
        );
        let done = sqlx::query(sqlx::AssertSqlSafe(alumni)).bind(&year).execute(&mut *run.tx).await?;
        run.counts.add("alumni", done.rows_affected());
        let students = format!(
            "UPDATE user_organization_link l SET l.is_alumni = 0 WHERE {COLLEGE_LINK} \
             AND l.graduation_year >= ? AND l.is_alumni = 1"
        );
        let done = sqlx::query(sqlx::AssertSqlSafe(students)).bind(&year).execute(&mut *run.tx).await?;
        run.counts.add("students", done.rows_affected());
        Ok(())
    }
}
