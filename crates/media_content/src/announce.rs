//! Announcing a new record (`_notify_new_media_content`).
//!
//! The decision is made before any write, from where the caller holds
//! `media_content.announce` (W4-MED-2): the three campus shows go to every
//! user only from a caller who holds it everywhere (verified Admins, the
//! Push Notifications capability); an Office Hours session goes to the
//! learners of its interest groups when the caller holds it everywhere or
//! as the `{code} IGLead` of every tagged group. Otherwise the record is
//! made without an announcement and the answer says so.
//!
//! The notifications are written in the record's transaction
//! ([`notify::dispatch::Outbox`]); a session tagged with no group has no one
//! to tell and is not counted as skipped.

use notify::dispatch::{Audience, Dispatch};
use platform::permission::Access;
use serde_json::{Value, json};

use crate::show::Show;

/// Appended to the success message when a record was not announced.
pub const SKIPPED_NOTE: &str = " It was not announced to all users: that needs the Push Notifications permission.";

/// Whether a caller with `access` announces a new `show` record tagged with
/// the interest groups `igs`.
///
/// ```
/// use media_content::{Show, announce::allowed};
/// use platform::permission::Access;
/// let lead = Access::InIgs(["web".to_owned()].into());
/// let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
/// assert!(allowed(Show::OfficeHours, &lead, &ids(&["web"])));
/// assert!(!allowed(Show::OfficeHours, &lead, &ids(&["web", "ai"])));
/// assert!(!allowed(Show::SaltMangoTree, &lead, &[]));
/// assert!(allowed(Show::GrabYourSuperpowers, &Access::Everywhere, &[]));
/// ```
pub fn allowed(show: Show, access: &Access, igs: &[String]) -> bool {
    if show.is_global() { matches!(access, Access::Everywhere) } else { igs.iter().all(|ig| access.covers_ig(ig)) }
}

/// What an announcement says about a new record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The record's show.
    pub show: Show,
    /// `media_content.id`.
    pub id: String,
    /// `title`.
    pub title: String,
    /// `performer`.
    pub performer: Option<String>,
    /// `campus`.
    pub campus: Option<String>,
    /// The record's `ig_media_content_link` ids (Office Hours).
    pub links: Vec<String>,
}

/// Python's `value or default`.
fn or(value: Option<&str>, default: &str) -> String {
    value.filter(|v| !v.is_empty()).unwrap_or(default).to_owned()
}

impl Notice {
    /// The template context Django built for the show.
    ///
    /// ```
    /// use media_content::{Show, announce::Notice};
    /// let n = Notice { show: Show::GrabYourSuperpowers, id: "r".into(), title: "T".into(), performer: Some(String::new()), campus: None, links: vec![] };
    /// assert_eq!(n.context(), serde_json::json!({"title": "T", "campus": "your campus", "performer": "TBA"}));
    /// ```
    pub fn context(&self) -> Value {
        let performer = || or(self.performer.as_deref(), "TBA");
        let campus = || or(self.campus.as_deref(), "your campus");
        match self.show {
            Show::OfficeHours => json!({"title": self.title, "performer": performer()}),
            Show::SaltMangoTree | Show::InspirationStation => json!({"title": self.title, "campus": campus()}),
            Show::GrabYourSuperpowers => json!({"title": self.title, "campus": campus(), "performer": performer()}),
        }
    }

    /// The dispatch, by `actor`; none for a session tagged with no group.
    pub fn dispatch<'a>(&'a self, actor: &'a str) -> Option<Dispatch<'a>> {
        let audience = if self.show.is_global() {
            Audience::Everyone
        } else if self.links.is_empty() {
            return None;
        } else {
            Audience::MediaIgLinks(self.links.iter().map(String::as_str).collect())
        };
        Some(Dispatch::new(self.show.kind(), audience, self.context()).about(&self.id).occurrence("1").by(actor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::dispatch::Kind;

    fn notice(show: Show, links: &[&str]) -> Notice {
        Notice {
            show,
            id: "r1".into(),
            title: "Talk".into(),
            performer: Some("Ann".into()),
            campus: Some("CET".into()),
            links: links.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn office_hours_need_every_tagged_group_and_the_campus_shows_need_everywhere() {
        let lead = Access::InIgs(["a".to_owned(), "b".to_owned()].into());
        let ids = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(allowed(Show::OfficeHours, &lead, &ids(&["a", "b"])));
        assert!(!allowed(Show::OfficeHours, &lead, &ids(&["a", "c"])));
        assert!(!allowed(Show::OfficeHours, &Access::Nowhere, &ids(&["a"])));
        assert!(allowed(Show::OfficeHours, &Access::Nowhere, &[]), "no group, no one to tell");
        assert!(allowed(Show::OfficeHours, &Access::Everywhere, &ids(&["z"])));
        for show in [Show::SaltMangoTree, Show::InspirationStation, Show::GrabYourSuperpowers] {
            assert!(allowed(show, &Access::Everywhere, &[]));
            assert!(!allowed(show, &lead, &[]));
            assert!(!allowed(show, &Access::Nowhere, &[]));
        }
    }

    #[test]
    fn contexts_and_audiences_follow_the_show() {
        let oh = notice(Show::OfficeHours, &["l1", "l2"]);
        assert_eq!(oh.context(), json!({"title": "Talk", "performer": "Ann"}));
        let d = oh.dispatch("me").unwrap();
        let want = Dispatch::new(Kind::OfficeHoursAnnounced, Audience::MediaIgLinks(vec!["l1", "l2"]), oh.context());
        assert_eq!(d, want.about("r1").occurrence("1").by("me"));
        assert_eq!(d.dedupe_key().as_deref(), Some("OFFICE_HOURS_ANNOUNCED:r1:1"));
        assert!(notice(Show::OfficeHours, &[]).dispatch("me").is_none());
        let smt = notice(Show::SaltMangoTree, &[]);
        assert_eq!(smt.context(), json!({"title": "Talk", "campus": "CET"}));
        let want = Dispatch::new(Kind::SaltMangoTreeAnnounced, Audience::Everyone, smt.context());
        assert_eq!(smt.dispatch("me").unwrap(), want.about("r1").occurrence("1").by("me"));
        let mut is = notice(Show::InspirationStation, &[]);
        is.campus = None;
        assert_eq!(is.context()["campus"], "your campus");
        let gys = notice(Show::GrabYourSuperpowers, &[]);
        assert_eq!(gys.dispatch("me").unwrap().dedupe_key().as_deref(), Some("GRAB_YOUR_SUPERPOWERS_ANNOUNCED:r1:1"));
    }
}
