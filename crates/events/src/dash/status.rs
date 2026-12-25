//! Event statuses and the review routing, with no database: Django's
//! `publish_policy.py` and the `APPROVAL_TRANSITIONS` / `PENDING_STATUSES`
//! tables of `admin_views.py` (`api/dashboard/events/`).
//!
//! | From | Admin approves | Campus approves | Mentor approves | Company owner approves |
//! |---|---|---|---|---|
//! | `pending_campus_approval` | `pending_approval`; a campus organiser: published | a campus organiser: published, else `pending_approval` | | |
//! | `pending_mentor_approval` | published | | campus IG: `pending_campus_approval`; global IG: `pending_approval` | `pending_approval` |
//! | `pending_approval` | published | | | |
//!
//! "Published" is then settled against the clock ([`terminal`]).

use chrono::NaiveDateTime;

/// Saved, not submitted.
pub const DRAFT: &str = "draft";
/// Waiting for the campus.
pub const PENDING_CAMPUS: &str = "pending_campus_approval";
/// Waiting for an Admin.
pub const PENDING_ADMIN: &str = "pending_approval";
/// Waiting for a mentor or the company owner.
pub const PENDING_MENTOR: &str = "pending_mentor_approval";
/// Live, not started.
pub const PUBLISHED: &str = "published";
/// Live, started.
pub const ONGOING: &str = "ongoing";
/// Ended.
pub const COMPLETED: &str = "completed";
/// Cancelled by a manager.
pub const CANCELLED: &str = "cancelled";
/// Refused by a reviewer.
pub const REJECTED: &str = "rejected";

/// The three review states (`PENDING_STATUSES`).
pub const PENDING: [&str; 3] = [PENDING_CAMPUS, PENDING_ADMIN, PENDING_MENTOR];

/// What the caller holds for one event, resolved by the caller
/// (`_resolve_publish_authority`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // one flag per Django argument
pub struct Standing {
    /// An Admin.
    pub admin: bool,
    /// A Campus Lead, Zonal or District Campus Lead of the organising campus.
    pub campus_authority: bool,
    /// An active campus mentor of the event's campus.
    pub campus_mentor: bool,
    /// An active IG mentor assigned to the organising IG.
    pub ig_mentor_assigned: bool,
    /// The owner or an accepted co-admin of the organising company.
    pub company_owner: bool,
}

/// `decide_publish_status`: where a submitted event goes, before the clock.
///
/// ```
/// use events::dash::status::{decide, Standing};
/// assert_eq!(decide("campus_ig", Standing::default()), "pending_mentor_approval");
/// assert_eq!(decide("campus_ig", Standing { campus_mentor: true, ..Standing::default() }), "pending_campus_approval");
/// assert_eq!(decide("partner", Standing::default()), "pending_approval");
/// assert_eq!(decide("partner", Standing { admin: true, ..Standing::default() }), "published");
/// ```
pub fn decide(organiser_type: &str, s: Standing) -> &'static str {
    if s.admin {
        return PUBLISHED;
    }
    match organiser_type {
        "campus_ig" if s.campus_mentor => PENDING_CAMPUS,
        "global_ig" if s.ig_mentor_assigned => PENDING_ADMIN,
        "campus" if s.campus_authority => PUBLISHED,
        "company" if s.company_owner => PENDING_ADMIN,
        "campus_ig" | "global_ig" | "company" => PENDING_MENTOR,
        "campus" => PENDING_CAMPUS,
        _ => PENDING_ADMIN,
    }
}

/// `resolve_terminal_status`: a published event that has ended is
/// completed, one that has started is ongoing; any other status passes.
///
/// ```
/// use events::dash::status::terminal;
/// let at = |h| chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(h, 0, 0).unwrap();
/// assert_eq!(terminal("published", at(10), at(12), at(9)), "published");
/// assert_eq!(terminal("published", at(10), at(12), at(10)), "ongoing");
/// assert_eq!(terminal("published", at(10), at(12), at(12)), "completed");
/// assert_eq!(terminal("pending_approval", at(10), at(12), at(13)), "pending_approval");
/// ```
pub fn terminal(routed: &'static str, start: NaiveDateTime, end: NaiveDateTime, now: NaiveDateTime) -> &'static str {
    if routed != PUBLISHED {
        routed
    } else if end <= now {
        COMPLETED
    } else if start <= now {
        ONGOING
    } else {
        PUBLISHED
    }
}

/// The admin tier's next status (`APPROVAL_TRANSITIONS`, a campus
/// organiser skipping the admin stage), before the clock; `None` when the
/// event is not pending.
///
/// ```
/// use events::dash::status::admin_next;
/// assert_eq!(admin_next("pending_campus_approval", "campus_ig"), Some("pending_approval"));
/// assert_eq!(admin_next("pending_campus_approval", "campus"), Some("published"));
/// assert_eq!(admin_next("pending_mentor_approval", "company"), Some("published"));
/// assert_eq!(admin_next("pending_approval", "admin"), Some("published"));
/// assert_eq!(admin_next("rejected", "admin"), None);
/// ```
pub fn admin_next(current: &str, organiser_type: &str) -> Option<&'static str> {
    match current {
        PENDING_CAMPUS if organiser_type == "campus" => Some(PUBLISHED),
        PENDING_CAMPUS => Some(PENDING_ADMIN),
        PENDING_ADMIN | PENDING_MENTOR => Some(PUBLISHED),
        _ => None,
    }
}

/// The campus tier's next status, before the clock.
///
/// ```
/// use events::dash::status::campus_next;
/// assert_eq!((campus_next("campus"), campus_next("campus_ig")), ("published", "pending_approval"));
/// ```
pub fn campus_next(organiser_type: &str) -> &'static str {
    if organiser_type == "campus" { PUBLISHED } else { PENDING_ADMIN }
}

/// Whether reaching `status` is announced to the event's audience
/// (`should_announce`).
///
/// ```
/// use events::dash::status::should_announce;
/// assert!(should_announce("ongoing") && should_announce("published") && !should_announce("completed"));
/// ```
pub fn should_announce(status: &str) -> bool {
    matches!(status, PUBLISHED | ONGOING)
}

/// Whether a review state.
///
/// ```
/// assert!(events::dash::status::is_pending("pending_approval"));
/// assert!(!events::dash::status::is_pending("rejected"));
/// ```
pub fn is_pending(status: &str) -> bool {
    PENDING.contains(&status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decide_covers_every_organiser() {
        let none = Standing::default();
        let all = Standing {
            campus_authority: true,
            campus_mentor: true,
            ig_mentor_assigned: true,
            company_owner: true,
            admin: false,
        };
        let cases = [
            ("global_ig", PENDING_MENTOR, PENDING_ADMIN),
            ("campus_ig", PENDING_MENTOR, PENDING_CAMPUS),
            ("campus", PENDING_CAMPUS, PUBLISHED),
            ("company", PENDING_MENTOR, PENDING_ADMIN),
            ("admin", PENDING_ADMIN, PENDING_ADMIN),
        ];
        for (kind, without, with) in cases {
            assert_eq!(decide(kind, none), without, "{kind}");
            assert_eq!(decide(kind, all), with, "{kind}");
            assert_eq!(decide(kind, Standing { admin: true, ..none }), PUBLISHED, "{kind}");
        }
        // Each flag counts only for its own organiser.
        assert_eq!(decide("campus", Standing { campus_mentor: true, ..none }), PENDING_CAMPUS);
        assert_eq!(decide("global_ig", Standing { company_owner: true, ..none }), PENDING_MENTOR);
    }
}
