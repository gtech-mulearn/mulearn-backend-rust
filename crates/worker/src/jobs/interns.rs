//! The intern jobs: Django's `mu_celery/intern_cron.py`, which no worker
//! ever imported, so none of them ever ran (W5-CEL-5). Each compares with
//! today's date in India; a member is someone holding a verified Intern or
//! Intern Lead link (W4-INT-7).
//!
//! | Job | UTC | Does |
//! |---|---|---|
//! | [`DailyStatus`] | 00:05 | ON_LEAVE on an approved leave day, the earlier status back after |
//! | [`TenureEnd`] | 18:30 | an ended tenure becomes INACTIVE, its leads and the Admins are told |
//! | [`TaskDeadlines`] | 00:10 | an open task past its deadline becomes OVERDUE |
//! | [`ReviewWindow`] | 18:35 | the monthly review window's first and last day notices |

use std::collections::BTreeMap;
use std::time::Duration;

use interns::member::HOLDS_MEMBER_ROLE;
use interns::membership::tenure::{self, Ended};
use interns::membership::{ActorRole, By};
use interns::model::{ACTIVE, APPROVED, AT_RISK, INACTIVE, ON_LEAVE, VERIFIABLE, WFH};
use interns::reviews::window;
use notify::dispatch::{Audience, Dispatch, Kind, Sent};
use platform::db::LOCK_CHUNK;
use serde_json::json;

use super::sweep::{Run, Sweep, recent};
use crate::registry::JobError;

/// The members with approved leave covering day `?`, `?`. A work-from-home
/// day is not leave (W4-INT-20: Django put a WFH intern ON_LEAVE).
const ON_LEAVE_TODAY: &str = "SELECT lr.user_id FROM intern_leave_request lr WHERE lr.status = ? \
     AND lr.leave_type <> ? AND lr.start_date <= ? AND lr.end_date >= ?";

/// `intern_daily_status_cron`: puts members inside their tenure ON_LEAVE
/// (keeping the status before) on a day approved leave covers, and gives
/// the earlier status back once no leave covers the day (AT_RISK and
/// INACTIVE are kept; anything else becomes ACTIVE). A row past its end
/// date is left to [`TenureEnd`].
#[derive(Default)]
pub struct DailyStatus;

impl Sweep for DailyStatus {
    const NAME: &'static str = "mu_celery.intern_cron.intern_daily_status_cron";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let today = run.today();
        let sql = format!(
            "UPDATE user_intern_team_link m SET m.previous_intern_status = m.intern_status, m.intern_status = ?, \
             m.status_reason = 'On approved leave', m.updated_at = ? \
             WHERE m.is_current = 1 AND m.join_date <= ? AND m.end_date >= ? AND m.intern_status NOT IN (?, ?) \
             AND {HOLDS_MEMBER_ROLE} AND m.user_id IN ({ON_LEAVE_TODAY})"
        );
        let done = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(ON_LEAVE)
            .bind(run.now)
            .bind(today)
            .bind(today)
            .bind(ON_LEAVE)
            .bind(INACTIVE)
            .bind(APPROVED)
            .bind(WFH)
            .bind(today)
            .bind(today)
            .execute(&mut *run.tx)
            .await?;
        run.counts.add("on_leave", done.rows_affected());
        let sql = format!(
            "UPDATE user_intern_team_link m SET \
             m.intern_status = CASE WHEN m.previous_intern_status IN (?, ?, ?) THEN m.previous_intern_status ELSE ? END, \
             m.previous_intern_status = NULL, m.status_reason = 'Approved leave ended', m.updated_at = ? \
             WHERE m.is_current = 1 AND m.intern_status = ? AND m.join_date <= ? AND m.end_date >= ? \
             AND m.user_id NOT IN ({ON_LEAVE_TODAY})"
        );
        let done = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(ACTIVE)
            .bind(AT_RISK)
            .bind(INACTIVE)
            .bind(ACTIVE)
            .bind(run.now)
            .bind(ON_LEAVE)
            .bind(today)
            .bind(today)
            .bind(APPROVED)
            .bind(WFH)
            .bind(today)
            .bind(today)
            .execute(&mut *run.tx)
            .await?;
        run.counts.add("back", done.rows_affected());
        Ok(())
    }
}

/// `intern_task_deadline_cron`: an unverified task whose deadline is
/// before today becomes OVERDUE, unless it is completed, already overdue,
/// or waiting for review (W4-INT-27: Django marked a submitted task
/// overdue while it waited for its lead). A task whose assignee no longer
/// exists is left alone: the foreign key refuses its status change, and
/// one such row would stop the whole run.
#[derive(Default)]
pub struct TaskDeadlines;

impl Sweep for TaskDeadlines {
    const NAME: &'static str = "mu_celery.intern_cron.intern_task_deadline_cron";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let [done_status, review_status] = VERIFIABLE;
        let done = sqlx::query(
            "UPDATE intern_task t JOIN `user` u ON u.id = t.assigned_to SET t.status = 'OVERDUE', t.updated_at = ? \
             WHERE t.deadline < ? AND t.is_verified = 0 AND t.status NOT IN (?, ?, 'OVERDUE')",
        )
        .bind(run.now)
        .bind(run.today())
        .bind(done_status)
        .bind(review_status)
        .execute(&mut *run.tx)
        .await?;
        run.counts.add("overdue", done.rows_affected());
        Ok(())
    }
}

/// Leaves out member `m` when they have a pending or approved review for
/// month `?`, `?` (year, month).
const SUBMITTED: &str = " AND m.user_id NOT IN (SELECT r.user_id FROM intern_monthly_review r \
     WHERE r.year = ? AND r.month = ? AND r.status <> 'REJECTED')";

/// `intern_monthly_review_window_cron`: on the review window's first day,
/// "review is open" to every working member; on its last day, "last day"
/// to those without a pending or approved review for the month. Other days
/// do nothing. The dedupe key (`<type>:<YYYY-MM>:<open|last_day>`) keeps a
/// second run from notifying anyone twice.
#[derive(Default)]
pub struct ReviewWindow;

impl Sweep for ReviewWindow {
    const NAME: &'static str = "mu_celery.intern_cron.intern_monthly_review_window_cron";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let today = run.today();
        let w = window::current(today);
        let (kind, occurrence, submitted) = if !w.is_open {
            return Ok(());
        } else if today == w.opens_on {
            (Kind::InternMonthlyReviewOpen, "open", "")
        } else if today == w.closes_on {
            (Kind::InternMonthlyReviewLastDay, "last_day", SUBMITTED)
        } else {
            return Ok(());
        };
        let sql = format!(
            "SELECT DISTINCT m.user_id FROM user_intern_team_link m WHERE {}{submitted} ORDER BY m.user_id",
            tenure::working()
        );
        let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(today).bind(today);
        if !submitted.is_empty() {
            q = q.bind(w.year).bind(w.month);
        }
        let users: Vec<String> = q.fetch_all(&mut *run.tx).await?;
        if users.is_empty() {
            return Ok(());
        }
        let entity = format!("{}-{:02}", w.year, w.month);
        let context = json!({
            "month_name": w.period_start.format("%B").to_string(),
            "year": w.year,
            "closes_on": w.closes_on.format("%d %b").to_string(),
        });
        let audience = Audience::Users(users.iter().map(String::as_str).collect());
        let d = Dispatch::new(kind, audience, context).about(&entity).occurrence(occurrence);
        let sent = run.out.dispatch(&mut run.tx, &d).await?;
        run.counts.add("notified", reached(&sent));
        Ok(())
    }
}

/// How many users a dispatch wrote to.
pub fn reached(sent: &Sent) -> usize {
    match sent {
        Sent::Personal(users) => users.len(),
        Sent::Broadcast(_) | Sent::Nothing => 0,
    }
}

/// `intern_tenure_end_cron`: every member's current row whose end date has
/// passed becomes INACTIVE with a TENURE_ENDED history row by the system
/// user (W4-INT-5), once per end date ([`tenure`]); the team's working
/// leads and the verified Admins (W4-INT-7) are told, the intern left out,
/// once per row and end date. Only tenures that ended in the last 48 hours
/// are told (W5-CEL-5).
#[derive(Default)]
pub struct TenureEnd;

impl Sweep for TenureEnd {
    const NAME: &'static str = "mu_celery.intern_cron.intern_tenure_end_cron";
    const DEADLINE: Duration = Duration::from_mins(15);

    async fn work(&self, run: &mut Run) -> Result<(), JobError> {
        let today = run.today();
        let candidates = tenure::ended(&mut run.tx, today).await?;
        if candidates.is_empty() {
            return Ok(());
        }
        let system = run.system_user().await?;
        let mut rows: Vec<Ended> = Vec::with_capacity(candidates.len());
        for chunk in candidates.chunks(LOCK_CHUNK) {
            rows.extend(tenure::lock(&mut run.tx, chunk.to_vec(), today).await?);
        }
        let by = By { actor: &system, role: ActorRole::System, now: run.now };
        tenure::end(&mut run.tx, &by, &rows).await?;
        run.counts.add("ended", rows.len());
        // The tenure ends at midnight in India after the end date: 18:30 UTC.
        let fresh: Vec<&Ended> =
            rows.iter().filter(|e| recent(e.end_date.and_hms_opt(18, 30, 0).unwrap_or_default(), run.now)).collect();
        run.counts.add("quiet", rows.len() - fresh.len());
        if fresh.is_empty() {
            return Ok(());
        }
        let mut teams: Vec<&str> = fresh.iter().map(|e| e.team_id.as_str()).collect();
        teams.sort_unstable();
        teams.dedup();
        let mut leads: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (team, lead) in tenure::leads(&mut run.tx, &teams, today).await? {
            leads.entry(team).or_default().push(lead);
        }
        let admins = mentors::notes::admins(&mut run.tx, None).await?;
        let notices: Vec<(&Ended, Vec<&str>, String)> = fresh
            .into_iter()
            .map(|e| {
                let mut to: Vec<&str> =
                    leads.get(&e.team_id).into_iter().flatten().chain(&admins).map(String::as_str).collect();
                to.sort_unstable();
                to.dedup();
                to.retain(|u| *u != e.user_id);
                (e, to, format!("tenure_end:{}", e.end_date))
            })
            .filter(|(_, to, _)| !to.is_empty())
            .collect();
        let dispatches: Vec<Dispatch<'_>> = notices
            .iter()
            .map(|(e, to, occurrence)| {
                let context = json!({
                    "full_name": e.full_name,
                    "muid": e.muid,
                    "team_name": e.team_name,
                    "end_date": interns::model::day(e.end_date),
                });
                Dispatch::new(Kind::InternTenureEnded, Audience::Users(to.clone()), context)
                    .about(&e.id)
                    .occurrence(occurrence)
            })
            .collect();
        let sent = run.out.dispatch_all(&mut run.tx, &dispatches).await?;
        run.counts.add("notified", sent.iter().map(reached).sum::<usize>());
        Ok(())
    }
}
