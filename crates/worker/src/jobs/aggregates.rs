//! The cached totals behind the organisation and circle lists: Django's
//! `refresh_org_aggregates` (mu_celery/org_aggregates_cron.py) and
//! `refresh_learning_circle_aggregates`
//! (mu_celery/learning_circle_aggregates_cron.py), every 15 minutes.
//!
//! Each is one `UPDATE` that computes the totals in SQL and writes only the
//! rows whose cached values differ. One run at a time: the run holds a
//! MySQL `GET_LOCK` on its own connection ([`crate::lock`]); Django's cache
//! lock was released by whichever run finished, so long runs overlapped
//! (W5-CEL-12).

use std::time::Duration;

use super::sweep::{Run, Sweep};
use crate::registry::JobError;

/// `refresh_org_aggregates`: each organisation's verified members, each
/// counted once however many links they hold, and the sum of their wallets;
/// an organisation without verified members goes back to zero.
#[derive(Default)]
pub struct OrgAggregates;

/// The organisation update. Its one `?`-free statement reads every verified
/// link once.
pub const ORG_SQL: &str = "UPDATE organization o \
     LEFT JOIN (SELECT pairs.org_id, COALESCE(SUM(w.karma), 0) AS karma, COUNT(*) AS members \
                FROM (SELECT DISTINCT org_id, user_id FROM user_organization_link WHERE verified = 1) pairs \
                LEFT JOIN wallet w ON w.user_id = pairs.user_id GROUP BY pairs.org_id) t ON t.org_id = o.id \
     SET o.cached_total_karma = COALESCE(t.karma, 0), o.cached_member_count = COALESCE(t.members, 0) \
     WHERE o.cached_total_karma <> COALESCE(t.karma, 0) OR o.cached_member_count <> COALESCE(t.members, 0)";

impl Sweep for OrgAggregates {
    const NAME: &'static str = "mu_celery.org_aggregates_cron.refresh_org_aggregates";
    const DEADLINE: Duration = Duration::from_secs(600);
    const EXCLUSIVE: bool = true;

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let done = sqlx::query(ORG_SQL).execute(&mut *run.tx).await?;
        run.counts.add("updated", done.rows_affected());
        Ok(())
    }
}

/// `refresh_learning_circle_aggregates`: each circle's total is the
/// approved karma its accepted members earned on tasks of the circle's
/// interest group (W5-CEL-13: Django counted unapproved karma too); a
/// member linked twice counts twice, as in Django. Every circle is ranked
/// 1..N by total, ties by `created_at, id` (W5-CEL-14: Django's order was
/// whatever MySQL returned).
#[derive(Default)]
pub struct CircleAggregates;

/// The circle update: totals and ranks with a window function.
pub const CIRCLE_SQL: &str = "UPDATE learning_circle lc \
     JOIN (SELECT c.id, COALESCE(k.total, 0) AS total, \
                  ROW_NUMBER() OVER (ORDER BY COALESCE(k.total, 0) DESC, c.created_at, c.id) AS place \
           FROM learning_circle c \
           LEFT JOIN (SELECT ucl.circle_id, SUM(kal.karma) AS total \
                      FROM user_circle_link ucl \
                      JOIN learning_circle lc2 ON lc2.id = ucl.circle_id \
                      JOIN karma_activity_log kal ON kal.user_id = ucl.user_id AND kal.appraiser_approved = 1 \
                      JOIN task_list t ON t.id = kal.task_id AND t.ig_id = lc2.ig_id \
                      WHERE ucl.accepted = 1 GROUP BY ucl.circle_id) k ON k.circle_id = c.id) r ON r.id = lc.id \
     SET lc.cached_total_karma = r.total, lc.cached_rank = r.place \
     WHERE lc.cached_total_karma <> r.total OR lc.cached_rank <> r.place";

impl Sweep for CircleAggregates {
    const NAME: &'static str = "mu_celery.learning_circle_aggregates_cron.refresh_learning_circle_aggregates";
    const DEADLINE: Duration = Duration::from_secs(600);
    const EXCLUSIVE: bool = true;

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let done = sqlx::query(CIRCLE_SQL).execute(&mut *run.tx).await?;
        run.counts.add("updated", done.rows_affected());
        Ok(())
    }
}
