//! Push notifications: a learner's devices and settings, and the team's
//! push tools (wave 2).
//!
//! Rust keeps the rows Django's push engine reads. A campaign's chunks are
//! sent by Django's Celery workers: `send` marks it `sending` and queues the
//! first chunk, and the Python beat task starts a scheduled one. A test push
//! goes out at once from Rust ([`sender`], through [`platform::fcm`]).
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
