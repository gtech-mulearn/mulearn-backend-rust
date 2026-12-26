//! The jobs `mulearn-worker` runs and when its scheduler starts them.
//!
//! Empty in the scaffold: the wave 5c job lanes port Django's tasks one
//! family at a time (BLUEPRINT-wave5 §4, discovery D Q5): the DB-only jobs,
//! `send_email`, the push family, `onboard_user`, the poster fetch, the
//! bulk achievement check. Each lane adds its handlers to [`registry`] and
//! its beat entries to [`SCHEDULE`], and removes them from Django in the
//! same deploy (`docs/modules/worker/README.md`). Until a task is added
//! here, a message for it is logged and dropped.

use crate::registry::Registry;
use crate::schedule::Entry;

/// Every handler this worker serves.
///
/// # Errors
/// Two handlers share a name.
#[allow(clippy::unnecessary_wraps)] // each job lane adds its handlers with `registry.add(...)?`
pub fn registry() -> anyhow::Result<Registry> {
    let registry = Registry::default();
    Ok(registry)
}

/// The beat entries Rust has taken over, in UTC.
pub const SCHEDULE: &[Entry] = &[];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_schedule_runs_only_registered_jobs() {
        let registry = registry().unwrap();
        registry.check(SCHEDULE).unwrap();
        for entry in SCHEDULE {
            assert!(registry.names().contains(&entry.job), "{}", entry.job);
        }
    }
}
