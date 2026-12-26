//! What every scheduled database job shares.
//!
//! A [`Sweep`] is one of Django's beat tasks that only reads and writes the
//! database. It runs on one transaction ([`Run`]): its changes, the
//! notifications it writes and the role syncs it records commit together,
//! so a status change is never left without its note (W5-CEL-19), and a dry
//! run ([`Mode::DryRun`], `mulearn-worker run <job> --dry-run`) is the same
//! run rolled back. Each run counts what it changed ([`Counts`]); the
//! worker logs the counts.
//!
//! Nine of these jobs never ran in Django (W5-CEL-5). Their first run
//! applies every state change, but a job writes a notification only for a
//! row whose deadline passed in the last [`BACKLOG_HOURS`] ([`recent`]) and
//! counts the others as `quiet` (discovery D Q4).

use std::fmt;
use std::future::Future;
use std::time::Duration;

use anyhow::anyhow;
use chrono::{NaiveDate, NaiveDateTime, TimeDelta};
use notify::dispatch::Outbox;
use platform::Core;
use platform::time::{ist_date, now_micros};
use sqlx::{MySql, Transaction};

use crate::registry::{Ctx, Job, JobError, NoArgs, Retry};

/// How old a passed deadline may be for its row to be notified.
pub const BACKLOG_HOURS: i64 = 48;

/// Whether a run keeps what it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Commit, then drop badges, queue pushes and sync roles.
    Apply,
    /// Roll everything back: only the counts are kept.
    DryRun,
}

/// What a run changed, by label, in the order first counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts(Vec<(&'static str, u64)>);

impl Counts {
    /// Adds `n` to `label`.
    ///
    /// ```
    /// let mut c = worker::jobs::sweep::Counts::default();
    /// assert_eq!(c.to_string(), "nothing");
    /// c.add("expired", 2);
    /// c.add("notified", 0);
    /// c.add("expired", 1);
    /// assert_eq!((c.get("expired"), c.get("other")), (3, 0));
    /// assert_eq!(c.to_string(), "expired=3 notified=0");
    /// ```
    pub fn add(&mut self, label: &'static str, n: impl TryInto<u64>) {
        let n = n.try_into().unwrap_or(u64::MAX);
        match self.0.iter_mut().find(|(l, _)| *l == label) {
            Some((_, total)) => *total = total.saturating_add(n),
            None => self.0.push((label, n)),
        }
    }

    /// The count of `label` (0 when never counted).
    pub fn get(&self, label: &str) -> u64 {
        self.0.iter().find(|(l, _)| *l == label).map_or(0, |(_, n)| *n)
    }
}

impl fmt::Display for Counts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("nothing");
        }
        let parts: Vec<String> = self.0.iter().map(|(l, n)| format!("{l}={n}")).collect();
        f.write_str(&parts.join(" "))
    }
}

/// One run of a [`Sweep`]: its transaction and what goes out after it.
pub struct Run {
    /// Shared dependencies.
    pub core: Core,
    /// Every read and write of the run.
    pub tx: Transaction<'static, MySql>,
    /// The notifications written in [`Run::tx`].
    pub out: Outbox,
    /// Users whose mentor roles changed, synced after the commit.
    pub changed: mentors::links::Changed,
    /// What the run changed.
    pub counts: Counts,
    /// The run's time (UTC).
    pub now: NaiveDateTime,
    /// Keep or roll back.
    pub mode: Mode,
}

impl Run {
    /// Opens a run at `now`.
    ///
    /// # Errors
    /// No connection.
    pub async fn begin(core: &Core, mode: Mode, now: NaiveDateTime) -> sqlx::Result<Self> {
        Ok(Self {
            tx: core.pool.begin().await?,
            out: Outbox::new(core),
            changed: mentors::links::Changed::default(),
            counts: Counts::default(),
            now,
            mode,
            core: core.clone(),
        })
    }

    /// Today in India, the date the intern jobs compare with.
    pub fn today(&self) -> NaiveDate {
        ist_date(self.now)
    }

    /// The system user (`SYSTEM_ADMIN_ID`), who acts for the jobs.
    ///
    /// # Errors
    /// Not set, or naming no account: no attempt can fix that.
    pub async fn system_user(&mut self) -> Result<String, JobError> {
        let Some(id) = self.core.settings.system_admin_id.clone() else {
            return Err(JobError::fail(anyhow!("SYSTEM_ADMIN_ID is not set")));
        };
        let found: Option<String> =
            sqlx::query_scalar("SELECT id FROM `user` WHERE id = ?").bind(&id).fetch_optional(&mut *self.tx).await?;
        found.ok_or_else(|| JobError::fail(anyhow!("SYSTEM_ADMIN_ID names no account")))
    }

    /// Ends the run: [`Mode::DryRun`] rolls back; [`Mode::Apply`] commits,
    /// then drops badges, queues pushes and syncs changed roles.
    ///
    /// # Errors
    /// The commit or rollback fails.
    pub async fn finish(self) -> Result<Counts, JobError> {
        let Self { core, tx, out, changed, counts, mode, .. } = self;
        match mode {
            Mode::DryRun => tx.rollback().await?,
            Mode::Apply => {
                out.commit(tx).await?;
                changed.sync(&core).await;
            }
        }
        Ok(counts)
    }
}

/// Whether a deadline that passed at `deadline` is recent enough at `now`
/// for its row to be notified (W5-CEL-5).
///
/// ```
/// use worker::jobs::sweep::recent;
/// let at = |h| chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(0, 0, 0).unwrap() + chrono::TimeDelta::hours(h);
/// assert!(recent(at(1), at(48)) && recent(at(48), at(48)));
/// assert!(!recent(at(0), at(48)));
/// ```
pub fn recent(deadline: NaiveDateTime, now: NaiveDateTime) -> bool {
    deadline > now - TimeDelta::hours(BACKLOG_HOURS)
}

/// A scheduled database job.
pub trait Sweep: Default + Send + Sync + 'static {
    /// The Celery task name, as `CELERY_BEAT_SCHEDULE` names it.
    const NAME: &'static str;
    /// How long a run may take (W5-CEL-11).
    const DEADLINE: Duration;
    /// One run at a time across every instance (W5-CEL-12).
    const EXCLUSIVE: bool = false;

    /// Does the job's work in `run`.
    fn work(&self, run: &mut Run) -> impl Future<Output = Result<(), JobError>> + Send;
}

/// Runs `job` once, now.
///
/// # Errors
/// The job's error, or a failed commit.
pub async fn once<S: Sweep>(job: &S, core: &Core, mode: Mode) -> Result<Counts, JobError> {
    let mut run = Run::begin(core, mode, now_micros()).await?;
    job.work(&mut run).await?;
    run.finish().await
}

/// A [`Sweep`] as the worker's handler: no arguments, no retry (beat
/// starts the next run).
#[derive(Default)]
pub struct Beat<S>(pub S);

impl<S: Sweep> Job for Beat<S> {
    const NAME: &'static str = S::NAME;
    const PARAMS: &'static [&'static str] = &[];
    const DEADLINE: Duration = S::DEADLINE;
    const RETRY: Retry = Retry::NEVER;
    const EXCLUSIVE: bool = S::EXCLUSIVE;
    type Args = NoArgs;

    async fn run(&self, ctx: &Ctx, _: NoArgs) -> Result<(), JobError> {
        let counts = once(&self.0, &ctx.core, Mode::Apply).await?;
        tracing::info!(job = S::NAME, %counts, "scheduled job done");
        Ok(())
    }
}
