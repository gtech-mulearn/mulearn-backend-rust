//! Mentorship sessions (Django api/dashboard/mentor/session_views.py and
//! `SessionCreateSerializer`, `SessionUpdateSerializer`,
//! `SessionListSerializer`, `AdminSessionVerifySerializer`,
//! serializers.py:1091-1505): create in [`create`], the mentor's own list,
//! detail, update, delete and completion in [`own`] and [`edit`], the
//! learner's available list in [`audience`] and the Admin list and verify in
//! [`admin`].
//!
//! Entity names come from SQL joins (an interest group for IG sessions, an
//! organisation for campus and company sessions), never one query per row.
//! The meeting link of a listed session is shown to an Admin, its creator,
//! its requester and its participants only (`utils/meeting_links.py`).

pub mod admin;
pub mod audience;
pub mod create;
pub mod edit;
pub mod form;
pub mod own;
pub mod recur;
pub mod store;

use std::collections::BTreeSet;

use chrono::{NaiveDate, NaiveDateTime};
use platform::sql::{Arg, fetch_in};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::model::Tier;

/// Django's text for a session the caller cannot reach.
pub const NOT_FOUND: &str = "Session not found.";
/// `Status.SCHEDULED`.
pub const SCHEDULED: &str = "SCHEDULED";
/// `Status.COMPLETED`.
pub const COMPLETED: &str = "COMPLETED";
/// `Status.REQUESTED`.
pub const REQUESTED: &str = "REQUESTED";

/// A session's kind (`MentorshipSession.SessionType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `IG_SESSION`: for the members of an interest group.
    Ig,
    /// `CAMPUS_SESSION`: for the students of a college.
    Campus,
    /// `COMPANY_SESSION`: for the members and mentors of a company.
    Company,
}

impl Kind {
    /// Every kind, in Django's order.
    pub const ALL: [Self; 3] = [Self::Ig, Self::Campus, Self::Company];

    /// The stored value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ig => "IG_SESSION",
            Self::Campus => "CAMPUS_SESSION",
            Self::Company => "COMPANY_SESSION",
        }
    }

    /// The kind of a stored value, ignoring case (MySQL compares it so).
    ///
    /// ```
    /// use mentors::sessions::Kind;
    /// assert_eq!(Kind::parse("ig_session"), Some(Kind::Ig));
    /// assert_eq!(Kind::parse("COMPANY_SESSION"), Some(Kind::Company));
    /// assert_eq!(Kind::parse("IG"), None);
    /// ```
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str().eq_ignore_ascii_case(value))
    }

    /// The grant that lets a mentor create one (`scope_type_map`).
    pub const fn tier(self) -> Tier {
        match self {
            Self::Ig => Tier::Ig,
            Self::Campus => Tier::Campus,
            Self::Company => Tier::Company,
        }
    }

    /// `session_type.split('_')[0].lower()`, for the missing grant text.
    ///
    /// ```
    /// use mentors::sessions::Kind;
    /// assert_eq!([Kind::Ig.word(), Kind::Campus.word(), Kind::Company.word()], ["ig", "campus", "company"]);
    /// ```
    pub const fn word(self) -> &'static str {
        match self {
            Self::Ig => "ig",
            Self::Campus => "campus",
            Self::Company => "company",
        }
    }
}

/// The joins naming a session's entity (`build_entity_maps`).
pub const ENTITY_JOINS: &str = " LEFT JOIN interest_group ig ON ig.id = s.entity_id AND s.session_type = 'IG_SESSION' \
     LEFT JOIN organization o ON o.id = s.entity_id AND s.session_type IN ('CAMPUS_SESSION', 'COMPANY_SESSION')";

/// The `FROM` of every session list (the creator joined for search).
pub const FROM: &str = "FROM mentorship_session s JOIN `user` u ON u.id = s.created_by";

/// `SessionListSerializer`'s columns, then the requester.
pub const SELECT: &str = "SELECT s.id, s.entity_id, COALESCE(ig.name, o.title) AS entity_name, \
     UPPER(s.session_type) AS session_type, s.title, s.description, s.mode, s.starts_at, s.ends_at, s.status, \
     s.created_by AS created_by_id, u.full_name AS created_by_name, s.created_at, s.max_participants, \
     s.meeting_link, s.venue, s.is_recurring, s.parent_session_id, s.recurrence_type, s.recurrence_interval, \
     s.recurrence_end_date, s.requested_by \
     FROM mentorship_session s JOIN `user` u ON u.id = s.created_by \
     LEFT JOIN interest_group ig ON ig.id = s.entity_id AND s.session_type = 'IG_SESSION' \
     LEFT JOIN organization o ON o.id = s.entity_id AND s.session_type IN ('CAMPUS_SESSION', 'COMPANY_SESSION')";

/// One listed session.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    /// Id.
    pub id: String,
    /// The interest group or organisation.
    pub entity_id: Option<String>,
    /// Its name.
    pub entity_name: Option<String>,
    /// The kind, upper case.
    pub session_type: String,
    /// Title.
    pub title: String,
    /// Description.
    pub description: Option<String>,
    /// `ONLINE`, `OFFLINE` or `HYBRID`.
    pub mode: String,
    /// Start (UTC).
    pub starts_at: NaiveDateTime,
    /// End (UTC).
    pub ends_at: NaiveDateTime,
    /// Status.
    pub status: String,
    /// Creator.
    pub created_by_id: String,
    /// Creator's name.
    pub created_by_name: Option<String>,
    /// Created.
    pub created_at: NaiveDateTime,
    /// The mentee cap.
    pub max_participants: Option<i32>,
    /// Meeting link.
    pub meeting_link: Option<String>,
    /// Venue.
    pub venue: Option<String>,
    /// Part of a series.
    pub is_recurring: Option<bool>,
    /// The series' first session.
    pub parent_session_id: Option<String>,
    /// `DAILY`, `WEEKLY` or `MONTHLY`.
    pub recurrence_type: Option<String>,
    /// Every how many days, weeks or months.
    pub recurrence_interval: Option<i32>,
    /// The series' last day.
    pub recurrence_end_date: Option<NaiveDate>,
    /// The learner who asked for it.
    pub requested_by: Option<String>,
}

/// A date as DRF writes it.
pub(crate) fn day(d: Option<NaiveDate>) -> Value {
    d.map_or(Value::Null, |d| Value::String(d.format("%Y-%m-%d").to_string()))
}

impl Row {
    /// `SessionListSerializer`, the meeting link hidden unless `link_shown`.
    pub fn json(&self, link_shown: bool) -> Value {
        json!({
            "id": self.id,
            "entity_id": self.entity_id,
            "entity_name": self.entity_name,
            "session_type": self.session_type,
            "title": self.title,
            "description": self.description,
            "mode": self.mode,
            "starts_at": drf_datetime(self.starts_at),
            "ends_at": drf_datetime(self.ends_at),
            "status": self.status,
            "created_by_id": self.created_by_id,
            "created_by_name": self.created_by_name,
            "created_at": drf_datetime(self.created_at),
            "max_participants": self.max_participants,
            "meeting_link": if link_shown { json!(self.meeting_link) } else { Value::Null },
            "venue": self.venue,
            "is_recurring": self.is_recurring,
            "parent_session_id": self.parent_session_id,
            "recurrence_type": self.recurrence_type,
            "recurrence_interval": self.recurrence_interval,
            "recurrence_end_date": day(self.recurrence_end_date),
        })
    }
}

/// Django's `_norm`: ids compare trimmed and without case.
fn norm(id: &str) -> String {
    id.trim().to_lowercase()
}

/// The sessions of `rows` whose meeting link `viewer` may see: those they
/// created, requested or take part in (`meeting_link_context`), normalised.
/// One query for the page.
///
/// # Errors
/// A failed query.
pub async fn shown_links(conn: &mut MySqlConnection, viewer: &str, rows: &[Row]) -> sqlx::Result<BTreeSet<String>> {
    let me = norm(viewer);
    let mut shown: BTreeSet<String> = rows
        .iter()
        .filter(|r| norm(&r.created_by_id) == me || r.requested_by.as_deref().map(norm).as_ref() == Some(&me))
        .map(|r| norm(&r.id))
        .collect();
    if rows.is_empty() {
        return Ok(shown);
    }
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let sql =
        "SELECT DISTINCT session_id FROM mentorship_session_user_link WHERE user_id = ? AND session_id IN ({ids})";
    let joined: Vec<(String,)> = fetch_in(conn, sql, &[Arg::Str(viewer.to_owned())], &ids).await?;
    shown.extend(joined.into_iter().map(|(id,)| norm(&id)));
    Ok(shown)
}

/// The rows as list items, every link shown (the mentor's own and the
/// Admin's lists).
pub fn items(rows: &[Row]) -> Vec<Value> {
    rows.iter().map(|r| r.json(true)).collect()
}

/// The rows as list items, links shown as `shown` (from [`shown_links`])
/// says.
pub fn items_for(rows: &[Row], shown: &BTreeSet<String>) -> Vec<Value> {
    rows.iter().map(|r| r.json(shown.contains(&norm(&r.id)))).collect()
}

/// One session by `filter` (a condition on `s`, its values in `args`).
///
/// # Errors
/// A failed query.
pub async fn one(conn: &mut MySqlConnection, filter: &str, args: Vec<Arg>) -> sqlx::Result<Option<Row>> {
    let sql = format!("{SELECT} WHERE {filter} LIMIT 1");
    platform::bind_args!(sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql)), args).fetch_optional(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, creator: &str, requester: Option<&str>) -> Row {
        let t = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(10, 0, 0).unwrap();
        Row {
            id: id.into(),
            entity_id: None,
            entity_name: None,
            session_type: "IG_SESSION".into(),
            title: "t".into(),
            description: None,
            mode: "ONLINE".into(),
            starts_at: t,
            ends_at: t,
            status: SCHEDULED.into(),
            created_by_id: creator.into(),
            created_by_name: None,
            created_at: t,
            max_participants: None,
            meeting_link: Some("https://meet".into()),
            venue: None,
            is_recurring: Some(false),
            parent_session_id: None,
            recurrence_type: None,
            recurrence_interval: None,
            recurrence_end_date: Some(t.date()),
            requested_by: requester.map(Into::into),
        }
    }

    #[test]
    fn the_link_is_hidden_unless_shown() {
        let r = row("S1", "u", None);
        assert_eq!(r.json(true)["meeting_link"], "https://meet");
        assert_eq!(r.json(false)["meeting_link"], Value::Null);
        assert_eq!(r.json(true)["recurrence_end_date"], "2026-01-05");
        assert_eq!(r.json(true)["starts_at"], "2026-01-05T10:00:00Z");
        let shown: BTreeSet<String> = ["s1".to_owned()].into();
        assert_eq!(items_for(&[r.clone(), row("s2", "u", None)], &shown)[0]["meeting_link"], "https://meet");
        assert_eq!(items_for(&[row("s2", "u", None)], &shown)[0]["meeting_link"], Value::Null);
        assert_eq!(items(&[r])[0]["meeting_link"], "https://meet");
    }

    #[test]
    fn kinds_map_to_their_grants() {
        assert_eq!(Kind::Ig.tier(), Tier::Ig);
        assert_eq!(Kind::Campus.tier(), Tier::Campus);
        assert_eq!(Kind::Company.tier(), Tier::Company);
        assert_eq!(norm(" AbC "), "abc");
    }
}
