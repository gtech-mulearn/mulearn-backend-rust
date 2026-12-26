//! Push notifications: a learner's devices and settings, and the team's
//! push tools (wave 2).
//!
//! Rust keeps the rows the push engine reads. `send` marks a campaign
//! `sending` and queues its first chunk; the chunks, the engine and the
//! start of scheduled campaigns run on the worker the push tasks are routed
//! to: Django's Celery workers, or `mulearn-worker` (`worker::jobs::push`,
//! wave 5c) once `MULEARN_RS_WORKER_TASKS` lists them. A test push goes out
//! at once from Rust ([`sender`], through [`platform::fcm`]).
//!
//! - [`devices`]: register, remove and "opened" (any login).
//! - [`prefs`]: a learner's quiet hours, muted categories and switches.
//! - [`config`]: the engine's global settings, rules and type switches.
//! - [`campaigns`]: team campaigns, their audiences, `send` and `cancel`.
//! - [`test_push`] and [`sender`]: a test push to the sender's own devices.
//! - [`stats`] and [`options`]: the team dashboard's numbers and picker.

pub mod campaigns;
pub mod config;
pub mod devices;
pub mod options;
pub mod prefs;
pub mod sender;
pub mod stats;
pub mod test_push;
