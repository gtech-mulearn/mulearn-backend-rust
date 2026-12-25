//! The four karma tasks of learning circles (Django `utils/types.py`
//! `Lc`, :170-184), awarded and taken back only through
//! [`tasks::karma`] (W4-LC-10). Each is given once per user and entity
//! (W4-LC-16): the circle for its creation, the meeting for the others.

use tasks::karma::Grant;

/// One task: its hashtag and the karma it gives here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Task {
    /// `task_list.hashtag`.
    pub hashtag: &'static str,
    /// Karma per user.
    pub karma: i64,
}

/// A circle created (+1, taken back when it is deleted).
pub const CREATE: Task = Task { hashtag: "#lc-meet-create", karma: 1 };
/// A meeting joined (+1 once per meeting).
pub const JOIN: Task = Task { hashtag: "#lc-meet-join", karma: 1 };
/// An attendee report submitted (+2, taken back when it is deleted).
pub const ATTENDEE_REPORT: Task = Task { hashtag: "#lc-attendee-report", karma: 2 };
/// An attendee approved in the meeting report (+5, taken back with it).
pub const MEETING_REPORT: Task = Task { hashtag: "#lc-meet-report", karma: 5 };

impl Task {
    /// The grant of this task by `by` for the entity `about`.
    ///
    /// ```
    /// use circles::karma::JOIN;
    /// let g = JOIN.grant("u1", "m1");
    /// assert_eq!(g, tasks::karma::Grant::new("#lc-meet-join", "u1").karma(1).about("m1"));
    /// ```
    #[must_use]
    pub fn grant<'a>(&self, by: &'a str, about: &'a str) -> Grant<'a> {
        Grant::new(self.hashtag, by).karma(self.karma).about(about)
    }
}
