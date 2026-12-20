//! Rules every task write path shares.
//!
//! - **Hashtags** (W2-TSK-4): stripped, and unique among all tasks, deleted
//!   ones included, compared under the column's collation. Django checked
//!   them on one of its four write paths. db-scripts alter 1.99 adds the
//!   unique key `uq_task_list_hashtag`, so a race the check misses becomes
//!   the same 400 ([`is_hashtag_clash`]).
//! - **System tasks** (W2-TSK-6): features look some tasks up by hashtag.
//!   Their hashtag cannot be changed and they cannot be deleted.
//! - **Bounds** (W2-TSK-14): karma is null (variable) or at least 1,
//!   `usage_count` at least 1, `bonus_karma` at least 0.
//! - **Links** (W2-TSK-26): `discord_link` is `http` or `https`.

use sqlx::MySqlConnection;

/// The largest value of an `int` column.
pub const INT_MAX: i64 = 2_147_483_647;
/// The smallest karma a task may give.
pub const KARMA_MIN: i64 = 1;
/// The smallest `usage_count`.
pub const USAGE_MIN: i64 = 1;
/// The smallest `bonus_karma`.
pub const BONUS_MIN: i64 = 0;

/// Another live task has the hashtag.
pub const HASHTAG_TAKEN: &str = "A task with this hashtag already exists.";
/// A deleted task has the hashtag.
pub const HASHTAG_DELETED: &str = "This hashtag was used by a deleted task.";
/// A system task's hashtag was changed.
pub const SYSTEM_HASHTAG: &str = "This is a system task: its hashtag cannot be changed.";
/// A system task was to be deleted.
pub const SYSTEM_DELETE: &str = "This is a system task and cannot be deleted.";

/// Hashtags features look up by name (W2-TSK-6): LC meetings
/// (`utils/types.py` `Lc`), intern karma, mucoin, the bot's introduction and
/// flagging tasks. Compared case-insensitively.
const PROTECTED: [&str; 12] = [
    "#lcmeetreport",
    "#lc-meet-create",
    "#lc-meet-join",
    "#lc-attendee-report",
    "#lc-meet-report",
    "#lc-meet-verify",
    "#intern-daily-log",
    "#intern-monthly-review",
    "#intern-task-verified",
    "#thc-introduction",
    "#lp24-introduction",
    "flagging-karma",
];

/// The prefix of the social-profile tasks (`#social_github`, ...).
const PROTECTED_PREFIX: &str = "#social_";

/// Whether features look this task up by its hashtag.
///
/// ```
/// use tasks::rules::is_protected;
/// assert!(is_protected("#LC-Meet-Join"));
/// assert!(is_protected("#social_github"));
/// assert!(is_protected("flagging-karma"));
/// assert!(!is_protected("#my-task"));
/// assert!(!is_protected("#social"));
/// ```
pub fn is_protected(hashtag: &str) -> bool {
    let lower = hashtag.trim().to_lowercase();
    PROTECTED.contains(&lower.as_str()) || lower.starts_with(PROTECTED_PREFIX)
}

/// The message when another task (`except` is the edited one) holds
/// `hashtag`, or `None`.
pub async fn hashtag_clash(
    conn: &mut MySqlConnection,
    hashtag: &str,
    except: Option<&str>,
) -> sqlx::Result<Option<&'static str>> {
    let deleted: Option<bool> = sqlx::query_scalar(
        "SELECT is_deleted <> 0 FROM task_list WHERE hashtag = ? AND id <> ? ORDER BY is_deleted, id LIMIT 1",
    )
    .bind(hashtag)
    .bind(except.unwrap_or_default())
    .fetch_optional(conn)
    .await?;
    Ok(deleted.map(|d| if d { HASHTAG_DELETED } else { HASHTAG_TAKEN }))
}

/// A write error, with a race on the hashtag's unique key as its 400.
pub fn clash(err: sqlx::Error) -> platform::envelope::ApiError {
    if is_hashtag_clash(&err) { crate::fields::error("hashtag", HASHTAG_TAKEN) } else { err.into() }
}

/// Whether a write failed on the hashtag's unique key (a race the check in
/// [`hashtag_clash`] could not see).
pub fn is_hashtag_clash(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("23000")
        && db.message().contains("uq_task_list_hashtag"))
}

/// Whether a `discord_link` may be stored: empty, or an `http(s)` URL.
///
/// ```
/// use tasks::rules::link_ok;
/// assert!(link_ok(""));
/// assert!(link_ok("https://discord.com/channels/1/2"));
/// assert!(!link_ok("javascript:alert(1)"));
/// ```
pub fn link_ok(link: &str) -> bool {
    link.is_empty() || platform::form::http_url_ok(link)
}

/// The `approval_status` values, sorted.
pub const APPROVAL_STATUSES: [&str; 4] = ["approved", "changes_requested", "pending", "rejected"];

/// The refusal of an unknown `approval_status` filter (W2-TSK-19 uses the
/// IG list's text for the review queue too).
///
/// ```
/// assert_eq!(
///     tasks::rules::bad_status(),
///     "Invalid approval_status. Allowed: approved, changes_requested, pending, rejected."
/// );
/// ```
pub fn bad_status() -> String {
    format!("Invalid approval_status. Allowed: {}.", APPROVAL_STATUSES.join(", "))
}
