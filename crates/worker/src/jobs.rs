//! The jobs `mulearn-worker` runs and when its scheduler starts them.
//!
//! Every scheduled job is a [`Plan`]: its beat entry, its handler and a way
//! to run it once from the command line. The worker serves every handler
//! ([`registry`]), but its scheduler starts only the jobs named in
//! `MULEARN_RS_WORKER_SCHEDULE` ([`enabled`]): a job moves from Celery beat
//! when it leaves `CELERY_BEAT_SCHEDULE` and joins that list in the same
//! deploy (discovery D Q5). `mulearn-worker run <job> [--dry-run]` runs one
//! once ([`once`]). The families are in `docs/modules/worker/README.md`.
//!
//! The queue-served families add only handlers: `send_email` and the
//! Rust-only mails ([`mail`]), `onboard_user` ([`discord`]), the poster
//! fetch ([`poster`]) and the push family ([`push`]), whose two beat
//! entries ([`push::SCHEDULE`]) start a queued run and have no run-once. A
//! task moves off Django as the README's "Moving a task" describes; a
//! message for a task not added here is logged and dropped.

pub mod achievements;
pub mod aggregates;
pub mod alumni;
pub mod authserver;
pub mod companies;
pub mod discord;
pub mod events;
pub mod interns;
pub mod mail;
pub mod media_cleanup;
pub mod mentors;
pub mod poster;
pub mod push;
pub mod push_logs;
pub mod sweep;

#[cfg(test)]
mod fixtures;
#[cfg(test)]
pub(crate) mod test_ctx;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_auth;
#[cfg(test)]
mod tests_interns;
#[cfg(test)]
mod tests_media;
#[cfg(test)]
mod tests_mentors;
#[cfg(test)]
mod tests_more;

use std::future::Future;
use std::pin::Pin;

use anyhow::{anyhow, bail};
use platform::Core;

use self::authserver::{Call, Remote};
use self::sweep::{Beat, Counts, Mode, Sweep};
use crate::lock::{job_lock, try_lock};
use crate::registry::{JobError, Registry};
use crate::schedule::{Entry, Every};

/// A run started from the command line.
type Once = fn(Core, Mode) -> Pin<Box<dyn Future<Output = Result<Counts, JobError>> + Send>>;

/// One scheduled job: when, and how to serve and run it.
#[derive(Clone, Copy)]
pub struct Plan {
    /// Its beat entry, in UTC.
    pub entry: Entry,
    /// One run at a time.
    pub exclusive: bool,
    /// Whether it has a dry run: rolled back for a database job, calling
    /// nothing for a [`Remote`] that offers one.
    pub dry_run: bool,
    once: Once,
    add: fn(&mut Registry) -> anyhow::Result<()>,
}

impl Plan {
    /// A database job ([`Sweep`]).
    pub fn sweep<S: Sweep>(every: Every) -> Self {
        Self {
            entry: Entry { job: S::NAME, every },
            exclusive: S::EXCLUSIVE,
            dry_run: true,
            once: |core, mode| Box::pin(async move { sweep::once(&S::default(), &core, mode).await }),
            add: |registry| registry.add(Beat(S::default())).map(drop),
        }
    }

    /// A job that calls another service ([`Remote`]).
    pub fn remote<R: Remote>(every: Every) -> Self {
        Self {
            entry: Entry { job: R::NAME, every },
            exclusive: true,
            dry_run: R::DRY_RUN,
            once: |core, mode| {
                Box::pin(async move {
                    match mode {
                        Mode::Apply => R::default().sweep(&core).await,
                        Mode::DryRun => R::default().rehearse(&core).await,
                    }
                })
            },
            add: |registry| registry.add(Call(R::default())).map(drop),
        }
    }
}

/// Every scheduled job, with Django's crontab (`CELERY_BEAT_SCHEDULE`,
/// settings.py:396-483; the authserver ones from `feat/futuremug-sso`).
pub fn plans() -> Vec<Plan> {
    let daily = |hour, minute| Every::Daily { hour, minute };
    vec![
        Plan::sweep::<push_logs::PurgePushLogs>(daily(1, 40)),
        Plan::sweep::<aggregates::OrgAggregates>(Every::Minutes(15)),
        Plan::sweep::<aggregates::CircleAggregates>(Every::Minutes(15)),
        Plan::sweep::<alumni::Alumni>(daily(0, 15)),
        Plan::sweep::<interns::DailyStatus>(daily(0, 5)),
        Plan::sweep::<interns::TenureEnd>(daily(18, 30)),
        Plan::sweep::<interns::TaskDeadlines>(daily(0, 10)),
        Plan::sweep::<interns::ReviewWindow>(daily(18, 35)),
        Plan::sweep::<mentors::Sessions>(Every::Minutes(15)),
        Plan::sweep::<mentors::Applications>(daily(0, 20)),
        Plan::sweep::<mentors::Grants>(daily(0, 25)),
        Plan::sweep::<companies::StaleJobs>(daily(0, 30)),
        Plan::sweep::<events::EventStatuses>(daily(0, 35)),
        Plan::remote::<authserver::ClearTokens>(Every::Hourly { minute: 50 }),
        Plan::remote::<authserver::Revocations>(Every::Minutes(15)),
        Plan::remote::<media_cleanup::MediaCleanup>(Every::Minutes(30)),
    ]
}

/// Every handler this worker serves: the scheduled jobs, the bulk
/// achievement check and the queue-served families.
///
/// # Errors
/// Two handlers share a name.
pub fn registry() -> anyhow::Result<Registry> {
    let mut registry = Registry::default();
    for plan in plans() {
        (plan.add)(&mut registry)?;
    }
    registry.add(achievements::BulkCheck)?;
    mail::add(&mut registry)?;
    discord::add(&mut registry)?;
    poster::add(&mut registry)?;
    push::add(&mut registry)?;
    Ok(registry)
}

/// Every scheduled job's entry, whether enabled or not: the plans', then
/// the push family's.
pub fn schedule() -> Vec<Entry> {
    plans().iter().map(|p| p.entry).chain(push::SCHEDULE).collect()
}

/// The entries of the jobs `names` enables (`MULEARN_RS_WORKER_SCHEDULE`).
///
/// # Errors
/// A name that is not a scheduled job, or one named twice: the worker does
/// not start.
pub fn enabled(names: &[String]) -> anyhow::Result<Vec<Entry>> {
    let all = schedule();
    let mut out: Vec<Entry> = Vec::with_capacity(names.len());
    for name in names {
        let Some(entry) = all.iter().find(|e| e.job == name) else {
            bail!("MULEARN_RS_WORKER_SCHEDULE: {name} is not a scheduled job");
        };
        if out.iter().any(|e| e.job == entry.job) {
            bail!("MULEARN_RS_WORKER_SCHEDULE names {name} twice");
        }
        out.push(*entry);
    }
    Ok(out)
}

/// Runs scheduled job `name` once now (`mulearn-worker run`), holding its
/// lock when it is exclusive.
///
/// # Errors
/// An unknown job, a dry run of a job that has none, the job running
/// elsewhere, or the job's own error.
pub async fn once(core: &Core, name: &str, mode: Mode) -> anyhow::Result<Counts> {
    if push::SCHEDULE.iter().any(|e| e.job == name) {
        bail!("{name} runs from the queue only; it has no run-once");
    }
    let Some(plan) = plans().into_iter().find(|p| p.entry.job == name) else {
        bail!("{name} is not a scheduled job");
    };
    if mode == Mode::DryRun && !plan.dry_run {
        bail!("{name} calls another service; it has no dry run");
    }
    let held = if plan.exclusive {
        Some(try_lock(&core.pool, &job_lock(name)).await?.ok_or_else(|| anyhow!("{name} is running elsewhere"))?)
    } else {
        None
    };
    let result = (plan.once)(core.clone(), mode).await;
    if let Some(held) = held {
        held.release().await;
    }
    result.map_err(|e| anyhow!("{name}: {e}"))
}
