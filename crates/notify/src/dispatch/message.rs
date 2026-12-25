//! One typed notification ([`Dispatch`], the arguments of Django's
//! `NotificationService.dispatch`) and what writing it did ([`Sent`]).

use chrono::NaiveDateTime;
use serde_json::Value;

use super::kind::Kind;
use super::recipients::Audience;

/// One typed notification (the arguments of `dispatch`).
#[derive(Debug, Clone, PartialEq)]
pub struct Dispatch<'a> {
    pub(super) kind: Kind,
    pub(super) audience: Audience<'a>,
    pub(super) context: Value,
    pub(super) entity_id: Option<&'a str>,
    pub(super) occurrence: &'a str,
    pub(super) actor_id: Option<&'a str>,
    pub(super) entity_type: Option<&'a str>,
    pub(super) redirect_url: Option<&'a str>,
    pub(super) expires_at: Option<NaiveDateTime>,
}

impl<'a> Dispatch<'a> {
    /// A `kind` notification to `audience`, its template filled from
    /// `context` (a JSON object, stored with the row).
    pub fn new(kind: Kind, audience: Audience<'a>, context: Value) -> Self {
        Self {
            kind,
            audience,
            context,
            entity_id: None,
            occurrence: "1",
            actor_id: None,
            entity_type: None,
            redirect_url: None,
            expires_at: None,
        }
    }

    /// About the entity `id`, which also keys the dedupe.
    #[must_use]
    pub fn about(mut self, id: &'a str) -> Self {
        self.entity_id = Some(id);
        self
    }

    /// The dedupe discriminator (default `"1"`: once per entity).
    #[must_use]
    pub fn occurrence(mut self, occurrence: &'a str) -> Self {
        self.occurrence = occurrence;
        self
    }

    /// Triggered by `actor_id`, who is left out of the audience.
    #[must_use]
    pub fn by(mut self, actor_id: &'a str) -> Self {
        self.actor_id = Some(actor_id);
        self
    }

    /// The entity type, instead of the type's own ([`Kind::entity_type`]).
    #[must_use]
    pub fn entity_type(mut self, entity_type: &'a str) -> Self {
        self.entity_type = Some(entity_type);
        self
    }

    /// The deep link (`redirect_url`, a broadcast's `url`).
    #[must_use]
    pub fn redirect(mut self, url: &'a str) -> Self {
        self.redirect_url = Some(url);
        self
    }

    /// When a broadcast leaves the feeds, instead of the type's default.
    #[must_use]
    pub fn expires(mut self, at: NaiveDateTime) -> Self {
        self.expires_at = Some(at);
        self
    }

    /// `<TYPE>:<entity>:<occurrence>`, or none without an entity.
    ///
    /// ```
    /// use notify::dispatch::{Audience, Dispatch, Kind};
    /// let d = Dispatch::new(Kind::LcInvite, Audience::User("u"), serde_json::json!({}));
    /// assert_eq!(d.dedupe_key(), None);
    /// assert_eq!(d.about("c1").occurrence("7").dedupe_key().as_deref(), Some("LC_INVITE:c1:7"));
    /// ```
    pub fn dedupe_key(&self) -> Option<String> {
        self.entity_id.map(|id| format!("{}:{id}:{}", self.kind.as_str(), self.occurrence))
    }

    /// The entity type: the one given, else the type's own.
    pub(super) fn entity(&self) -> Option<&'a str> {
        self.entity_type.or(self.kind.entity_type())
    }
}

/// What a dispatch wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    /// Nothing: no text, no audience (an unknown event), or a broadcast
    /// without a writer.
    Nothing,
    /// A row for each of these users; none for those who already had one
    /// under the dedupe key.
    Personal(Vec<String>),
    /// The broadcast row, new or the one its dedupe key wrote before.
    Broadcast(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_dispatch_defaults_to_once_per_entity() {
        let d = Dispatch::new(Kind::EventCancelled, Audience::EventInterested("e"), json!({"event_title": "x"}));
        assert_eq!((d.occurrence, d.actor_id, d.entity_id, d.expires_at), ("1", None, None, None));
        assert_eq!(d.entity(), Some("event"));
        let at = NaiveDateTime::default();
        let d = d.about("e").by("a").entity_type("other").redirect("/r").expires(at).occurrence("2");
        assert_eq!(d.dedupe_key().as_deref(), Some("EVENT_CANCELLED:e:2"));
        assert_eq!(
            (d.actor_id, d.entity(), d.redirect_url, d.expires_at),
            (Some("a"), Some("other"), Some("/r"), Some(at))
        );
        let none = Dispatch::new(Kind::AdminBroadcast, Audience::Everyone, json!({}));
        assert_eq!(none.entity(), None);
    }
}
