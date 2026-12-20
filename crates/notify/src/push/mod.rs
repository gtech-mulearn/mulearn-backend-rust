//! Push notifications: a learner's devices and settings, and the team's
//! push tools (wave 2).
//!
//! Rust keeps the rows Django's push engine reads. **Sending** stays on
//! Python until wave 5 (Celery and FCM): `push/admin/test/` and
//! `push/admin/campaigns/{id}/send/` are routed to Django, and a scheduled
//! campaign is started by the Python beat task. Rust only needs to know
//! whether FCM is set up ([`platform::config::Settings::push_configured`]);
//! it never reads the credentials.
//!
//! - [`devices`]: register, remove and "opened" (any login).
//! - [`prefs`]: a learner's quiet hours, muted categories and switches.
//! - [`config`]: the engine's global settings, rules and type switches.
//! - [`campaigns`]: team campaigns, their audiences and `cancel`.
//! - [`stats`] and [`options`]: the team dashboard's numbers and picker.

pub mod campaigns;
pub mod config;
pub mod devices;
pub mod options;
pub mod prefs;
pub mod stats;
