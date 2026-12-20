//! Which broadcasts a user sees: Django's `_broadcast_audience_q` and its
//! `expires_at > now` filter, as one SQL term over `broadcast_notification b`.
//!
//! | `target_type` | The user sees it when |
//! |---|---|
//! | `global` | always |
//! | `campus` | they have a verified link to that organisation |
//! | `interest_group` | they have an active LEARNER link to that IG (W2-NTF-6: mentors and leads do not) |
//! | `campus_ig` | the chapter's campus is one of theirs (verified) and its IG one of their LEARNER IGs |
//! | `event_interest` | they said they are going to that event |
//! | `event_coowners` | they co-own that event or created it |
//!
//! Every membership is read through an indexed subquery, so a call costs
//! the same whatever the audience size.

use chrono::NaiveDateTime;
use platform::sql::Arg;

/// The verified organisations of the user bound at `?`.
macro_rules! orgs {
    () => {
        "SELECT uol.org_id FROM user_organization_link uol WHERE uol.user_id = ? AND uol.verified <> 0"
    };
}

/// The IGs the user bound at `?` learns in.
macro_rules! learner_igs {
    () => {
        "SELECT uil.ig_id FROM user_ig_link uil WHERE uil.user_id = ? AND uil.assignment_type = 'LEARNER' AND uil.is_active <> 0"
    };
}

/// How many times [`VISIBLE`] binds the user id, after the time.
const USER_BINDS: usize = 7;

/// `b` is unexpired and reaches the user. Bind [`visible_args`].
pub const VISIBLE: &str = concat!(
    "b.expires_at > ? AND (b.target_type = 'global'",
    " OR (b.target_type = 'campus' AND b.target_id IN (",
    orgs!(),
    "))",
    " OR (b.target_type = 'interest_group' AND b.target_id IN (",
    learner_igs!(),
    "))",
    " OR (b.target_type = 'campus_ig' AND b.target_id IN (SELECT cic.id FROM campus_ig_chapter cic WHERE cic.org_id IN (",
    orgs!(),
    ") AND cic.ig_id IN (",
    learner_igs!(),
    ")))",
    " OR (b.target_type = 'event_interest' AND b.target_id IN",
    " (SELECT ei.event_id FROM events_interest ei WHERE ei.user_id = ?))",
    " OR (b.target_type = 'event_coowners' AND (b.target_id IN",
    " (SELECT ec.event_id FROM events_connection ec WHERE ec.entity_id = ? AND ec.entity_type = 'co_owner')",
    " OR b.target_id IN (SELECT e.id FROM events e WHERE e.created_by = ?))))"
);

/// The values of [`VISIBLE`]'s `?`, in order.
///
/// ```
/// let args = notify::audience::visible_args("u1", chrono::NaiveDateTime::default());
/// assert_eq!(args.len(), notify::audience::VISIBLE.matches('?').count());
/// ```
pub fn visible_args(user_id: &str, now: NaiveDateTime) -> Vec<Arg> {
    std::iter::once(Arg::Time(now)).chain(std::iter::repeat_n(Arg::Str(user_id.to_owned()), USER_BINDS)).collect()
}
