//! Django's `ManagementType` values (`utils/types.py`): the dynamic
//! management types an Admin grants, in Django's enum order.
//!
//! The `types/` dropdown answers [`ALL`], and a grant's `type` must be one of
//! them exactly ([`is_known`]; Django checks `value not in
//! ManagementType.get_all_values()` in Python, so case counts). Only some
//! types are checked by a rule (`permission_rules.rs`); the others grant
//! nothing yet, though an Admin may grant them.

/// `ManagementType.CAMPUS`.
pub const CAMPUS: &str = "Campus";
/// `ManagementType.HACKATHON`.
pub const HACKATHON: &str = "Hackathon";
/// `ManagementType.USER_MANAGEMENT`.
pub const USER_MANAGEMENT: &str = "User Management";
/// `ManagementType.MANAGE_ORGANIZATION`: organisation transfers.
pub const MANAGE_ORGANIZATION: &str = "Manage Organization";
/// `ManagementType.TASK_MANAGEMENT`.
pub const TASK_MANAGEMENT: &str = "Task Management";
/// `ManagementType.INTEREST_GROUP`.
pub const INTEREST_GROUP: &str = "Interest Group";
/// `ManagementType.COLLEGE_LEVELS`.
pub const COLLEGE_LEVELS: &str = "College Levels";
/// `ManagementType.KARMA_VOUCHER`.
pub const KARMA_VOUCHER: &str = "Karma Voucher";
/// `ManagementType.ERROR_LOG`.
pub const ERROR_LOG: &str = "Error Log";
/// `ManagementType.DYNAMIC_TYPE`.
pub const DYNAMIC_TYPE: &str = "Dynamic Type";
/// `ManagementType.MANAGE_ROLES`.
pub const MANAGE_ROLES: &str = "Manage Roles";
/// `ManagementType.MANAGE_LOCATIONS`.
pub const MANAGE_LOCATIONS: &str = "Manage Locations";
/// `ManagementType.CHANNELS`.
pub const CHANNELS: &str = "Channels";
/// `ManagementType.URL_SHORTENER`.
pub const URL_SHORTENER: &str = "Url Shortener";
/// `ManagementType.DISCORD_MODERATION`: the Discord moderation pages.
pub const DISCORD_MODERATION: &str = "Discord Moderation";
/// `ManagementType.PUSH_NOTIFICATIONS`: team announcements and push.
pub const PUSH_NOTIFICATIONS: &str = "Push Notifications";
/// `ManagementType.ACHIEVEMENT_MANAGEMENT`: achievement administration.
pub const ACHIEVEMENT_MANAGEMENT: &str = "Achievement Management";
/// `ManagementType.LC_REPORTS`: learning circle reports and contacts.
pub const LC_REPORTS: &str = "LC Reports";

/// Every type, in Django's enum order (`ManagementType.get_all_values()`).
pub const ALL: [&str; 18] = [
    CAMPUS,
    HACKATHON,
    USER_MANAGEMENT,
    MANAGE_ORGANIZATION,
    TASK_MANAGEMENT,
    INTEREST_GROUP,
    COLLEGE_LEVELS,
    KARMA_VOUCHER,
    ERROR_LOG,
    DYNAMIC_TYPE,
    MANAGE_ROLES,
    MANAGE_LOCATIONS,
    CHANNELS,
    URL_SHORTENER,
    DISCORD_MODERATION,
    PUSH_NOTIFICATIONS,
    ACHIEVEMENT_MANAGEMENT,
    LC_REPORTS,
];

/// Whether `kind` is one of [`ALL`], exactly (Django's "Enter a valid type"
/// check).
///
/// ```
/// use platform::capability::kind::is_known;
/// assert!(is_known("Discord Moderation") && is_known("LC Reports"));
/// assert!(!is_known("discord moderation") && !is_known(" Campus") && !is_known(""));
/// ```
pub fn is_known(kind: &str) -> bool {
    ALL.contains(&kind)
}
