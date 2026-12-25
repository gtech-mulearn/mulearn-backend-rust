//! The intern module's fixed values (Django `utils/types.py` `Intern*`) and
//! the small rules several routes share.

/// `InternStatus.ACTIVE`.
pub const ACTIVE: &str = "ACTIVE";
/// `InternStatus.AT_RISK`.
pub const AT_RISK: &str = "AT_RISK";
/// `InternStatus.ON_LEAVE`: only approved leave sets it.
pub const ON_LEAVE: &str = "ON_LEAVE";
/// `InternStatus.INACTIVE`.
pub const INACTIVE: &str = "INACTIVE";
/// Every `InternStatus`, in Django's order.
pub const STATUSES: [&str; 4] = [ACTIVE, AT_RISK, ON_LEAVE, INACTIVE];

/// `InternTaskStatus`, in Django's order.
pub const TASK_STATUSES: [&str; 6] =
    ["NOT_STARTED", "IN_PROGRESS", "COMPLETED", "WAITING_FOR_REVIEW", "ON_HOLD", "OVERDUE"];
/// `InternTaskStatus.intern_editable()`: what an intern may set by hand.
pub const INTERN_EDITABLE: [&str; 4] = ["IN_PROGRESS", "COMPLETED", "ON_HOLD", "WAITING_FOR_REVIEW"];
/// `InternTaskStatus.COMPLETED`.
pub const COMPLETED: &str = "COMPLETED";
/// `InternTaskStatus.NOT_STARTED`.
pub const NOT_STARTED: &str = "NOT_STARTED";

/// `InternLeaveType`, in Django's order.
pub const LEAVE_TYPES: [&str; 4] = ["SICK", "CASUAL", "EMERGENCY", "WFH"];
/// `InternLeaveType.WFH`: working from home, which is not leave (F-Q7).
pub const WFH: &str = "WFH";
/// `InternLeaveStatus.PENDING` (also `InternSubmissionStatus.PENDING`).
pub const PENDING: &str = "PENDING";
/// `InternLeaveStatus.APPROVED`.
pub const APPROVED: &str = "APPROVED";
/// `InternSubmissionStatus.REJECTED`.
pub const REJECTED: &str = "REJECTED";
/// `InternLeaveStatus.CANCELLED`.
pub const CANCELLED: &str = "CANCELLED";

/// `InternHashtag.DAILY_LOG_HASHTAG`.
pub const DAILY_LOG_HASHTAG: &str = "#intern-daily-log";
/// `InternHashtag.DAILY_LOG_KARMA`: a submitted timesheet earns nothing.
pub const DAILY_LOG_KARMA: i64 = 0;
/// `InternKarmaSource.DAILY_LOG`.
pub const DAILY_LOG_SOURCE: &str = "DAILY_LOG";

/// `working_membership_error` for no current row (or an INACTIVE one).
pub const NOT_ACTIVE: &str = "Not an active intern.";

/// The most karma one verified task may earn (F-Q1, W4-INT-1).
pub const KARMA_CAP: i64 = 100;
/// Task states a Lead may verify (F-Q1).
pub const VERIFIABLE: [&str; 2] = [COMPLETED, "WAITING_FOR_REVIEW"];

/// Why `karma` may not be awarded for a task in `status`, or `None`. Part 2's
/// verify route calls it.
///
/// ```
/// use interns::model::verify_error;
/// assert_eq!(verify_error("COMPLETED", 100), None);
/// assert_eq!(verify_error("WAITING_FOR_REVIEW", 0), None);
/// assert!(verify_error("COMPLETED", 101).unwrap().contains("100"));
/// assert!(verify_error("NOT_STARTED", 5).is_some());
/// ```
pub fn verify_error(status: &str, karma: i64) -> Option<String> {
    if !VERIFIABLE.contains(&status) {
        return Some("Only COMPLETED or WAITING_FOR_REVIEW tasks can be verified.".to_owned());
    }
    (karma > KARMA_CAP).then(|| format!("karma_awarded can be at most {KARMA_CAP}."))
}

/// Django's `self_review_error`, for everyone, Admins included (F-Q2,
/// W4-INT-2): nobody reviews their own record. Part 2's review routes call it.
///
/// ```
/// use interns::model::self_review_error;
/// assert_eq!(self_review_error("u1", "u1", "leave request").unwrap(), "You can't review your own leave request.");
/// assert_eq!(self_review_error("u1", "u2", "task"), None);
/// ```
pub fn self_review_error(owner: &str, caller: &str, what: &str) -> Option<String> {
    (owner == caller).then(|| format!("You can't review your own {what}."))
}

/// A date as Django's `{d:%d %b %Y}` writes it.
///
/// ```
/// let d = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
/// assert_eq!(interns::model::day(d), "05 Jan 2026");
/// ```
pub fn day(d: chrono::NaiveDate) -> String {
    d.format("%d %b %Y").to_string()
}
