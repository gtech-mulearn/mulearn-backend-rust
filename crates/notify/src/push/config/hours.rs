//! The hours a change of the global settings may leave
//! (`_check_hour_ranges`, Django PR #3538).
//!
//! Equal default quiet hours mean no quiet hours, and a learner who turns
//! quiet hours back on gets the defaults ([`crate::push::prefs`]), which
//! would then be refused. The reminder window does not wrap past midnight,
//! so it must end after it starts. A pair the change does not touch is not
//! checked, so a row saved before the check still takes other changes.
//!
//! The stored row is read under the section lock, so two admins each moving
//! one end of a pair cannot together save an unusable pair.

use serde_json::{Map, Value};

/// The default quiet hours, start and end.
const QUIET: [&str; 2] = ["default_quiet_start", "default_quiet_end"];
/// The reminder window, start and end.
const WINDOW: [&str; 2] = ["nudge_window_start", "nudge_window_end"];

/// Equal default quiet hours.
pub const QUIET_EQUAL: &str = "Default quiet hours need different start and end hours.";
/// A reminder window that ends at or before its start.
pub const WINDOW_BACKWARDS: &str = "The reminder window must end after it starts.";

/// Whether `patch` sets an hour [`check`] looks at.
///
/// ```
/// use notify::push::config::hours::touched;
/// use serde_json::json;
/// assert!(touched(json!({"nudge_window_end": 9}).as_object().unwrap()));
/// assert!(!touched(json!({"daily_cap": 3}).as_object().unwrap()));
/// ```
pub fn touched(patch: &Map<String, Value>) -> bool {
    QUIET.iter().chain(&WINDOW).any(|k| patch.contains_key(*k))
}

/// `patch` over `global` (the code defaults under the stored row), checked
/// as Django checks it: the quiet hours first, then the window.
///
/// ```
/// use notify::push::config::hours::{QUIET_EQUAL, check};
/// use serde_json::json;
/// let global = json!({"default_quiet_start": 22, "default_quiet_end": 8});
/// assert_eq!(check(&global, json!({"default_quiet_start": 8}).as_object().unwrap()), Err(QUIET_EQUAL));
/// assert_eq!(check(&global, json!({"default_quiet_start": 9}).as_object().unwrap()), Ok(()));
/// ```
///
/// # Errors
/// [`QUIET_EQUAL`] or [`WINDOW_BACKWARDS`].
pub fn check(global: &Value, patch: &Map<String, Value>) -> Result<(), &'static str> {
    let value = |k: &str| patch.get(k).or_else(|| global.get(k)).unwrap_or(&Value::Null);
    let touches = |pair: &[&str; 2]| pair.iter().any(|k| patch.contains_key(*k));
    if touches(&QUIET) && value(QUIET[0]) == value(QUIET[1]) {
        return Err(QUIET_EQUAL);
    }
    // Only whole numbers pass the PATCH checks; a stored value that is not
    // one cannot be compared, and Django would have failed on it.
    let backwards = match (value(WINDOW[0]).as_i64(), value(WINDOW[1]).as_i64()) {
        (Some(start), Some(end)) => end <= start,
        _ => false,
    };
    if touches(&WINDOW) && backwards {
        return Err(WINDOW_BACKWARDS);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::push::config::defaults::GLOBAL;

    fn run(stored: &Value, patch: &Value) -> Result<(), &'static str> {
        let global = crate::push::config::store::merge(&GLOBAL, stored);
        check(&global, patch.as_object().unwrap())
    }

    #[test]
    fn hours_are_checked_over_the_stored_row_and_the_defaults() {
        let none = json!({});
        assert_eq!(run(&none, &json!({"default_quiet_start": 8})), Err(QUIET_EQUAL), "the default end is 8");
        assert_eq!(run(&none, &json!({"default_quiet_start": 8, "default_quiet_end": 22})), Ok(()));
        assert_eq!(run(&none, &json!({"nudge_window_end": 10})), Err(WINDOW_BACKWARDS), "the default start is 10");
        assert_eq!(run(&none, &json!({"nudge_window_end": 9})), Err(WINDOW_BACKWARDS));
        assert_eq!(run(&none, &json!({"nudge_window_start": 23, "nudge_window_end": 24})), Ok(()), "to midnight");
        assert_eq!(run(&json!({"nudge_window_end": 9}), &json!({"nudge_window_start": 6})), Ok(()));
        assert_eq!(run(&json!({"nudge_window_end": 9}), &json!({"nudge_window_start": 9})), Err(WINDOW_BACKWARDS));
        assert_eq!(run(&json!({"default_quiet_start": 8}), &json!({"daily_cap": 5})), Ok(()), "untouched pairs pass");
        let both = json!({"default_quiet_end": 22, "nudge_window_end": 1});
        assert_eq!(run(&none, &both), Err(QUIET_EQUAL), "the quiet hours are checked first");
        assert_eq!(run(&json!({"nudge_window_start": "x"}), &json!({"nudge_window_end": 1})), Ok(()));
    }
}
