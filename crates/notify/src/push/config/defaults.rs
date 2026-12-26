//! The code defaults of the push settings (Django's `api/push/config.py`),
//! and what an admin may change.
//!
//! The Python engine reads the same defaults: a change here must be made
//! there too until the engine moves to Rust (wave 5).

use std::sync::LazyLock;

use serde_json::{Value, json};

/// `DEFAULT_GLOBAL`, in Django's key order.
pub static GLOBAL: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "kill_switch": false,
        "daily_cap": 6,
        "engagement_daily_cap": 1,
        "max_per_minute": 6000,
        "default_quiet_start": 22,
        "default_quiet_end": 8,
        "default_timezone": "Asia/Kolkata",
        "nudge_window_start": 10,
        "nudge_window_end": 20,
        "fatigue_lookback_days": 14,
        "max_backoff_days": 14,
        "chunk_size": 1000,
    })
});

/// The whole numbers in `global` an admin may set, with their bounds
/// (`GLOBAL_LIMITS`).
pub const GLOBAL_LIMITS: [(&str, i64, i64); 10] = [
    ("daily_cap", 0, 50),
    ("engagement_daily_cap", 0, 10),
    ("max_per_minute", 60, 60_000),
    ("default_quiet_start", 0, 23),
    ("default_quiet_end", 0, 23),
    ("nudge_window_start", 0, 23),
    ("nudge_window_end", 1, 24),
    ("fatigue_lookback_days", 1, 60),
    ("max_backoff_days", 1, 60),
    ("chunk_size", 50, 5000),
];

/// `{name: [lo, hi]}` of [`GLOBAL_LIMITS`], in its order: the `limits` of
/// the settings answer, so editors bound their inputs as PATCH checks them.
///
/// ```
/// let limits = notify::push::config::defaults::limits();
/// assert_eq!(limits["daily_cap"], serde_json::json!([0, 50]));
/// assert_eq!(limits.as_object().unwrap().keys().next().map(String::as_str), Some("daily_cap"));
/// assert_eq!(limits.as_object().unwrap().len(), 10);
/// ```
#[must_use]
pub fn limits() -> Value {
    Value::Object(GLOBAL_LIMITS.iter().map(|&(name, lo, hi)| (name.to_owned(), json!([lo, hi]))).collect())
}

/// `DEFAULT_RULES`, in Django's rule and key order.
pub static RULES: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "MEETING_SOON": {
            "enabled": true, "weight": 100, "urgent": true, "lead_minutes_min": 60, "lead_minutes_max": 120,
            "variants": [
                {"key": "see_you", "title": "{circle} meets soon", "body": "{meeting} starts at {time}. See you there."},
                {"key": "bugs", "title": "{circle} at {time}",
                 "body": "Up next: {meeting}. Bring your doubts, we'll bring the bugs."},
                {"key": "seat", "title": "Your seat at {circle} is waiting",
                 "body": "{meeting} starts at {time}. Grab a chai and join."},
                {"key": "starts_at", "title": "{time}: {circle}",
                 "body": "{meeting} is on. Questions welcome, cameras optional."},
                {"key": "nudge", "title": "{circle} starts in a bit ⏰", "body": "{meeting} at {time}. Come say hi."},
            ],
        },
        "EVENT_SOON": {
            "enabled": true, "weight": 80, "urgent": true, "lead_hours": 24,
            "variants": [
                {"key": "coming_up", "title": "{event} is coming up", "body": "It starts {when}. You marked it interested."},
                {"key": "interested", "title": "You said \"interested\". Here we go.",
                 "body": "{event} starts {when}. Charge your laptop before it starts."},
                {"key": "calendar", "title": "{event}, {when}", "body": "You're on the interested list. See you there."},
                {"key": "heads_up", "title": "Heads up: {event}", "body": "Starts {when}. Bring a friend who'd like it too."},
                {"key": "ready", "title": "Ready for {event}? 🎟️", "body": "It kicks off {when}."},
            ],
        },
        "STREAK_RESCUE": {
            "enabled": true, "weight": 70, "urgent": false, "min_streak_days": 2, "local_hour_start": 18,
            "local_hour_end": 20, "cooldown_hours": 24,
            "variants": [
                {"key": "keep", "title": "Keep your {days}-day streak", "body": "One task today keeps it going."},
                {"key": "ctrl_s", "title": "Ctrl + S your streak 💾",
                 "body": "{days} days saved so far. Today's task makes it {days_plus_one}."},
                {"key": "not_found", "title": "404: today's task not found",
                 "body": "Find one in 10 minutes and keep your {days}-day streak alive."},
                {"key": "commit", "title": "git commit to day {days_plus_one}",
                 "body": "{days} days in a row. One task today, no force-push needed."},
                {"key": "strong", "title": "{days} days strong", "body": "Don't let today break it. One small task is enough."},
            ],
        },
        "COMEBACK": {
            "enabled": true, "weight": 50, "urgent": false, "tiers_days": [3, 7, 14, 30],
            "variants": [
                {"key": "kept_going", "title": "Your interest groups kept going",
                 "body": "{count} new tasks since you left. Pick one up.",
                 "body_no_tasks": "It's been {days} days. Your next task is waiting."},
                {"key": "missed_you", "title": "Your groups missed you. Mostly.",
                 "body": "{count} new tasks dropped while you were away. Start with a short one.",
                 "body_no_tasks": "{days} days away. A 10-minute task is a good way back."},
                {"key": "door_open", "title": "The door's still open 👋",
                 "body": "{count} new tasks are waiting. Pick the easiest one.",
                 "body_no_tasks": "It's been {days} days. Start small, one task."},
                {"key": "new_stuff", "title": "New tasks since you've been gone",
                 "body": "{count} of them. One is probably just your thing.",
                 "body_no_tasks": "{days} days since your last visit. Come see what's new."},
                {"key": "restart", "title": "Restart, not from scratch",
                 "body": "Your karma's still here, plus {count} new tasks to try.",
                 "body_no_tasks": "Your karma's still here after {days} days. Pick up a task."},
            ],
        },
    })
});

/// The placeholders each rule's copy may use (`RULE_PLACEHOLDERS`).
pub fn placeholders(rule: &str) -> Option<&'static [&'static str]> {
    Some(match rule {
        "MEETING_SOON" => &["circle", "meeting", "time"],
        "EVENT_SOON" => &["event", "when"],
        "STREAK_RESCUE" => &["days", "days_plus_one"],
        "COMEBACK" => &["count", "days"],
        _ => return None,
    })
}

/// The placeholders of COMEBACK's `body_no_tasks`.
pub const NO_TASKS_PLACEHOLDERS: &[&str] = &["days"];

/// Single-copy keys stored before copy versions existed (`LEGACY_COPY_KEYS`).
pub const LEGACY_COPY_KEYS: [&str; 4] = ["title", "body", "body_with_tasks", "body_default"];

/// The old single-copy keys `rule` had (`legacy_copy_keys`).
pub fn legacy_copy_keys(rule: &str) -> &'static [&'static str] {
    if rule == "COMEBACK" { &["title", "body_with_tasks", "body_default"] } else { &["title", "body"] }
}

/// The activity types whose metadata allows a push (`TYPE_META` entries
/// with `PUSH`), in Django's order.
pub const PUSH_TYPES: [&str; 43] = [
    "LC_JOIN_REQUEST",
    "LC_JOIN_APPROVED",
    "LC_JOIN_REJECTED",
    "LC_MEETING_SCHEDULED",
    "LC_MEMBER_REMOVED",
    "LC_MEMBER_LEFT",
    "LC_INVITE",
    "EVENT_PUBLISHED",
    "EVENT_APPROVAL_STAGE",
    "EVENT_REJECTED",
    "EVENT_CO_OWNER_ADDED",
    "ADMIN_EVENT_PENDING",
    "CAMPUS_EVENT_PENDING",
    "MENTOR_EVENT_PENDING",
    "EVENT_CO_OWNER_REMOVED",
    "EVENT_CANCELLED",
    "EVENT_COLLAB_INVITED",
    "EVENT_COLLAB_ACCEPTED",
    "EVENT_COLLAB_REJECTED",
    "EVENT_COLLAB_REMOVED",
    "ADMIN_COMPANY_PENDING",
    "COMPANY_VERIFIED",
    "COMPANY_REJECTED",
    "COMPANY_DEACTIVATED",
    "COMPANY_REACTIVATED",
    "COMPANY_DELEGATE_INVITED",
    "COMPANY_DELEGATE_REVOKED",
    "COMPANY_DELEGATE_LEFT",
    "MENTOR_NOMINATED",
    "COMPANY_MENTOR_APPLICATION_SUBMITTED",
    "COMPANY_MENTOR_APPLICATION_APPROVED",
    "COMPANY_MENTOR_APPLICATION_REJECTED",
    "JOB_PENDING_APPROVAL",
    "JOB_APPROVED",
    "JOB_NEEDS_REVISION",
    "JOB_REJECTED",
    "JOB_APPLICATION_STATUS",
    "KARMA_AWARDED",
    "KARMA_REMOVED",
    "OFFICE_HOURS_ANNOUNCED",
    "SALT_MANGO_TREE_ANNOUNCED",
    "INSPIRATION_STATION_ANNOUNCED",
    "GRAB_YOUR_SUPERPOWERS_ANNOUNCED",
];

/// Push-eligible types that stay off until an admin turns them on
/// (`DEFAULT_TYPES_OFF`).
pub const TYPES_OFF: [&str; 8] = [
    "EVENT_PUBLISHED",
    "OFFICE_HOURS_ANNOUNCED",
    "SALT_MANGO_TREE_ANNOUNCED",
    "INSPIRATION_STATION_ANNOUNCED",
    "GRAB_YOUR_SUPERPOWERS_ANNOUNCED",
    "ADMIN_EVENT_PENDING",
    "ADMIN_COMPANY_PENDING",
    "JOB_PENDING_APPROVAL",
];
