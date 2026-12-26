//! `mulearn-worker`: μLearn's background jobs in Rust (wave 5c).
//!
//! It replaces Django's Celery worker and beat (`mulearnbackend/celery.py`,
//! `mu_celery/`, `CELERY_BEAT_SCHEDULE`) one task at a time, on the same
//! Redis broker and in the same message format (discovery D Q1-Q3):
//!
//! | Piece | Module | Replaces |
//! |---|---|---|
//! | consumer | [`consumer`] | `celery worker`, acknowledging after the handler instead of before |
//! | messages | [`message`] | kombu 5.x / Celery protocol 2 decoding, with refusals (W5-CEL-2) |
//! | handlers | [`registry`], [`jobs`] | `@shared_task`, registered explicitly (W5-CEL-5, -6) |
//! | delayed work | [`due`] | `countdown`, `eta` and `self.retry` held in memory (W5-CEL-7, -8) |
//! | list operations | [`queue`] | kombu's Redis transport |
//! | scheduler | [`schedule`], [`scheduler`], [`lock`] | `celery beat` (W5-CEL-12, -20) |
//! | operations | [`ops`], [`stop`], [`run`], [`cli`] | none: probes, metrics, graceful stop, one run by hand |
//!
//! The design is [ADR 0036](../../../docs/adr/0036-rust-worker-at-least-once-due-entries-leader.md);
//! moving a task from Python is in `docs/modules/worker/README.md`.
#![forbid(unsafe_code)]

pub mod cli;
pub mod consumer;
pub mod due;
pub mod jobs;
pub mod lock;
pub mod message;
pub mod ops;
pub mod queue;
pub mod registry;
pub mod run;
pub mod schedule;
pub mod scheduler;
pub mod stop;

#[cfg(test)]
mod test_env;
#[cfg(test)]
mod test_jobs;
#[cfg(test)]
mod testing;

use std::sync::Arc;

use chrono::{DateTime, Utc};

/// The time, as the worker's loops read it (tests set their own).
pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// The system clock.
pub fn system_clock() -> Clock {
    Arc::new(Utc::now)
}
