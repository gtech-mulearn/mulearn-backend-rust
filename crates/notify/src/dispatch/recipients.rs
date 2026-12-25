//! Who a typed notification goes to (Django `Audience` and
//! `AudienceResolver`, api/notification/audience.py).
//!
//! Each audience becomes one query plan, used both to list the recipients
//! and to count them for the broadcast switch, so the two always agree.
//! Every audience keeps active accounts only, counts them exactly, and
//! leaves the actor out (W4-NTF-1); Admins are the holders of a verified,
//! active, unrevoked Admins link (W4-NTF-3). Event audiences read the
//! event once.

use platform::sql::{Arg, expand_ids};
use platform::{active_user, held_link};

use crate::write::Target;

/// Who a notification goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Audience<'a> {
    /// One user (`Audience.user`).
    User(&'a str),
    /// These users (`Audience.users`).
    Users(Vec<&'a str>),
    /// Every verified Admin (`Audience.admins`).
    Admins,
    /// A circle's accepted members (`Audience.lc_members`).
    CircleMembers(&'a str),
    /// A circle's accepted leads (`Audience.lc_lead`).
    CircleLeads(&'a str),
    /// The people an event is for, by its organiser (`Audience.event_scope`).
    EventScope(&'a str),
    /// Everyone interested in an event (`Audience.event_interested`).
    EventInterested(&'a str),
    /// Every user (`Audience.all`).
    Everyone,
    /// Learners of the interest groups behind these `ig_media_content_link`
    /// ids (`Audience.ig_via_media_content_links`).
    MediaIgLinks(Vec<&'a str>),
}

/// A recipient query: the `FROM … WHERE …` that yields `u.id`, and its
/// arguments.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plan {
    from: String,
    args: Vec<Arg>,
}

impl Plan {
    fn new(from: impl Into<String>, args: Vec<Arg>) -> Self {
        Self { from: from.into(), args }
    }

    /// Users linked through `table l` where `cond` holds.
    fn linked(table: &str, cond: &str, args: Vec<Arg>) -> Self {
        Self::new(format!("FROM {table} l JOIN `user` u ON u.id = l.user_id WHERE {cond}"), args)
    }

    fn everyone() -> Self {
        Self::new("FROM `user` u WHERE 1 = 1", Vec::new())
    }

    /// The statement listing (`select` = `DISTINCT u.id`) or counting
    /// (`COUNT(DISTINCT u.id)`) the plan's active users other than `actor`.
    pub(crate) fn sql(&self, select: &str, actor: Option<&str>) -> (String, Vec<Arg>) {
        let mut args = self.args.clone();
        let mut sql = format!("SELECT {select} {} AND {}", self.from, active_user!());
        if let Some(actor) = actor {
            sql.push_str(" AND u.id <> ?");
            args.push(Arg::Str(actor.to_owned()));
        }
        (sql, args)
    }
}

/// The `events` columns an event audience reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, sqlx::FromRow)]
pub(crate) struct Event {
    pub(crate) organiser_type: Option<String>,
    pub(crate) scope_org_id: Option<String>,
    pub(crate) organiser_ig_id: Option<String>,
    pub(crate) organiser_org_id: Option<String>,
    pub(crate) organiser_ci_id: Option<String>,
}

/// Verified members of the organisation bound at `?`.
const CAMPUS: &str = "l.org_id = ? AND l.verified = 1";

/// Users with any active link to the IG bound at `?`.
const IG: &str = "l.ig_id = ? AND l.is_active = 1";

fn s(v: &str) -> Arg {
    Arg::Str(v.to_owned())
}

impl Event {
    /// Django's `_fetch_ids` branch for the event's organiser.
    pub(crate) fn plan(&self) -> Plan {
        let org = |id: &Option<String>| s(id.as_deref().unwrap_or(""));
        match self.organiser_type.as_deref() {
            Some("campus") => Plan::linked("user_organization_link", CAMPUS, vec![org(&self.scope_org_id)]),
            Some("global_ig") => Plan::linked("user_ig_link", IG, vec![org(&self.organiser_ig_id)]),
            Some("campus_ig") => match &self.organiser_ig_id {
                // The campus's members who are in the IG; the whole campus
                // when the IG has no active member.
                Some(ig) => Plan::linked(
                    "user_organization_link",
                    "l.org_id = ? AND l.verified = 1 AND (NOT EXISTS (SELECT 1 FROM user_ig_link a \
                     WHERE a.ig_id = ? AND a.is_active = 1) OR EXISTS (SELECT 1 FROM user_ig_link g \
                     WHERE g.ig_id = ? AND g.is_active = 1 AND g.user_id = u.id))",
                    vec![org(&self.scope_org_id), s(ig), s(ig)],
                ),
                None => Plan::linked("user_organization_link", CAMPUS, vec![org(&self.scope_org_id)]),
            },
            Some("company") => Plan::linked("user_organization_link", CAMPUS, vec![org(&self.organiser_org_id)]),
            _ => Plan::everyone(),
        }
    }

    /// The broadcast row that can stand in for the audience
    /// (`broadcast_target`); none for company events. Events of every
    /// organiser that reaches everyone broadcast to everyone, not only
    /// Admin events (W4-NTF-2).
    pub(crate) fn target(&self) -> Option<Target<'_>> {
        match self.organiser_type.as_deref() {
            Some("campus") => self.scope_org_id.as_deref().map(Target::Campus),
            Some("global_ig") => self.organiser_ig_id.as_deref().map(Target::InterestGroup),
            Some("campus_ig") => self.organiser_ci_id.as_deref().map(Target::CampusIg),
            Some("company") => None,
            _ => Some(Target::Global),
        }
    }
}

/// How an audience is resolved.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Resolve<'a> {
    /// Known ids, checked in one query with every other dispatch's.
    Ids(Vec<&'a str>),
    /// A query plan, and the broadcast that can replace it.
    Query(Plan, Option<Target<'a>>),
    /// Nobody (an unknown event, no link ids).
    Nobody,
}

impl<'a> Audience<'a> {
    /// The plan of every audience but an event's, which needs its row
    /// ([`Event::plan`]).
    pub(crate) fn resolve(&self, event: Option<&'a Event>) -> Resolve<'a> {
        let one = |table: &str, cond: &str, id: &str| Resolve::Query(Plan::linked(table, cond, vec![s(id)]), None);
        match self {
            Self::User(id) => Resolve::Ids(vec![id]),
            Self::Users(ids) => Resolve::Ids(ids.clone()),
            Self::Admins => Resolve::Query(
                Plan::linked(
                    "user_role_link",
                    concat!("l.role_id IN (SELECT r.id FROM role r WHERE r.title = ?) AND ", held_link!("l")),
                    vec![s(platform::permission::role::ADMINS)],
                ),
                None,
            ),
            Self::CircleMembers(id) => one("user_circle_link", "l.circle_id = ? AND l.accepted = 1", id),
            Self::CircleLeads(id) => one("user_circle_link", "l.circle_id = ? AND l.lead = 1 AND l.accepted = 1", id),
            Self::EventScope(_) => match event {
                Some(e) => Resolve::Query(e.plan(), e.target()),
                None => Resolve::Nobody,
            },
            Self::EventInterested(id) => Resolve::Query(
                Plan::linked("events_interest", "l.event_id = ?", vec![s(id)]),
                Some(Target::EventInterest(id)),
            ),
            Self::Everyone => Resolve::Query(Plan::everyone(), Some(Target::Global)),
            Self::MediaIgLinks(ids) if ids.is_empty() => Resolve::Nobody,
            Self::MediaIgLinks(ids) => Resolve::Query(
                Plan::linked(
                    "user_ig_link",
                    &expand_ids(
                        "l.assignment_type = 'LEARNER' AND l.is_active = 1 AND l.ig_id IN \
                         (SELECT m.ig_id FROM ig_media_content_link m WHERE m.id IN ({ids}))",
                        ids.len(),
                    ),
                    ids.iter().map(|id| s(id)).collect(),
                ),
                None,
            ),
        }
    }

    /// The event an event audience reads.
    pub(crate) fn event_id(&self) -> Option<&'a str> {
        match self {
            Self::EventScope(id) => Some(id),
            _ => None,
        }
    }
}

/// Reads the event of an event audience.
pub(crate) async fn event(conn: &mut sqlx::MySqlConnection, id: &str) -> sqlx::Result<Option<Event>> {
    sqlx::query_as(
        "SELECT CAST(organiser_type AS CHAR) AS organiser_type, scope_org_id, organiser_ig_id, organiser_org_id, \
         organiser_ci_id FROM events WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(conn)
    .await
}

#[cfg(test)]
#[path = "recipients_tests.rs"]
mod tests;
