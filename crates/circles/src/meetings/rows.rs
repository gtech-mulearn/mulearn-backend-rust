//! The meeting rows of the three feeds: `CircleMeetupMinSerializer`
//! (ser:640-732) for a circle's meetings and the caller's feed, and
//! `CircleMeetupPublicSerializer` (ser:600-637) for the public feed.
//!
//! One query loads a page of rows with their circle, interest group,
//! organisation, creator and attendee count ([`SELECT`]); one more each
//! loads the caller's attendee rows and circle memberships for the whole
//! page ([`Viewer::load`]), never a query per row (W4-LC-14).
//!
//! `meet_link` is shown only to the circle's members and its creator, and
//! is `null` for everyone else, anonymous callers included (W4-LC-18,
//! owner decision A-Q3). The venue and coordinates stay, since offline
//! meetings are advertised. `org` is left out when the circle has none, as
//! DRF did.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDateTime;
use platform::sql::{Arg, fetch_in};
use platform::time::drf_datetime;
use serde::Serialize;
use sqlx::MySqlPool;

use super::time;

/// `FROM` of the feeds' counts, with the joins their filters use.
pub const FROM: &str = "FROM circle_meeting_log m JOIN learning_circle lc ON lc.id = m.circle_id \
                        JOIN interest_group ig ON ig.id = lc.ig_id";

/// `SELECT` of the feeds' rows ([`Listed`]).
pub const SELECT: &str = "SELECT m.id, m.title, m.description, o.title AS org, lc.ig_id, ig.name AS ig_name, m.mode, \
     m.is_recurring, m.recurrence_type, m.recurrence, m.meet_place, m.circle_id, m.coord_x, m.coord_y, m.meet_time, \
     m.meet_link, m.duration, cu.full_name AS created_by, m.created_by AS created_by_id, \
     lc.created_by AS circle_creator, \
     (SELECT COUNT(*) FROM circle_meet_attendees a WHERE a.meet_id = m.id) AS attendees_count \
     FROM circle_meeting_log m JOIN learning_circle lc ON lc.id = m.circle_id \
     JOIN interest_group ig ON ig.id = lc.ig_id LEFT JOIN organization o ON o.id = lc.org_id \
     LEFT JOIN `user` cu ON cu.id = m.created_by";

/// One meeting of a feed, as [`SELECT`] reads it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Listed {
    id: String,
    title: String,
    description: String,
    org: Option<String>,
    ig_id: String,
    ig_name: String,
    mode: String,
    is_recurring: bool,
    recurrence_type: Option<String>,
    recurrence: Option<i32>,
    meet_place: String,
    circle_id: String,
    coord_x: f32,
    coord_y: f32,
    meet_time: NaiveDateTime,
    meet_link: Option<String>,
    duration: i32,
    created_by: Option<String>,
    created_by_id: String,
    circle_creator: String,
    attendees_count: i64,
}

/// A `FLOAT` column as Django showed it: the text MySQL sends, read as a
/// Python float (so `10.5` is `10.5`, not `10.5` widened to 17 digits).
///
/// ```
/// assert_eq!(circles::meetings::rows::coord(76.2673_f32), 76.2673);
/// assert_eq!(circles::meetings::rows::coord(0.0), 0.0);
/// ```
pub fn coord(v: f32) -> f64 {
    v.to_string().parse().unwrap_or_else(|_| f64::from(v))
}

/// What the caller is to the meetings of one page.
#[derive(Debug, Default)]
pub struct Viewer {
    user: Option<String>,
    circles: HashSet<String>,
    attending: HashMap<String, bool>,
}

impl Viewer {
    /// The caller's memberships in the page's circles and, when
    /// `attendance`, their attendee rows of its meetings (the first one by
    /// time when there are several).
    ///
    /// # Errors
    /// A query fails.
    pub async fn load(pool: &MySqlPool, user: Option<&str>, rows: &[Listed], attendance: bool) -> sqlx::Result<Self> {
        let Some(user) = user else { return Ok(Self::default()) };
        let circles: Vec<&str> = rows.iter().map(|r| r.circle_id.as_str()).collect();
        let sql = "SELECT DISTINCT circle_id FROM user_circle_link WHERE user_id = ? AND accepted = 1 \
                   AND circle_id IN ({ids})";
        let member: Vec<(String,)> = fetch_in(pool, sql, &[Arg::Str(user.to_owned())], &circles).await?;
        let mut attending = HashMap::new();
        if attendance {
            let meets: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
            let sql = "SELECT meet_id, is_joined FROM circle_meet_attendees WHERE user_id = ? AND meet_id IN ({ids}) \
                       ORDER BY created_at DESC, id DESC";
            let found: Vec<(String, bool)> = fetch_in(pool, sql, &[Arg::Str(user.to_owned())], &meets).await?;
            attending.extend(found);
        }
        Ok(Self { user: Some(user.to_owned()), circles: member.into_iter().map(|(c,)| c).collect(), attending })
    }

    /// Whether the caller may see the link of a meeting of `circle`.
    fn sees_link(&self, circle: &str, creator: &str) -> bool {
        self.user.as_deref() == Some(creator) || self.circles.contains(circle)
    }

    /// The link of `row` as the caller may see it.
    fn link(&self, row: &Listed) -> Option<String> {
        row.meet_link.clone().filter(|_| self.sees_link(&row.circle_id, &row.circle_creator))
    }
}

/// A row of a circle's meetings and of the caller's feed.
#[derive(Debug, Serialize)]
#[expect(clippy::struct_excessive_bools, reason = "the wire keys")]
pub struct MinRow {
    id: String,
    title: String,
    description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    org: Option<String>,
    ig_id: String,
    ig_name: String,
    mode: String,
    is_recurring: bool,
    recurrence_type: Option<String>,
    recurrence: Option<i32>,
    meet_place: String,
    is_rsvp: bool,
    can_remove_rsvp: bool,
    circle_id: String,
    coord_x: f64,
    coord_y: f64,
    meet_time: String,
    meet_link: Option<String>,
    is_started: bool,
    is_ended: bool,
    is_joined: bool,
    attendees_count: i64,
    created_by: Option<String>,
    created_by_id: String,
}

/// A row of the public feed.
#[derive(Debug, Serialize)]
pub struct PublicRow {
    id: String,
    title: String,
    description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    org: Option<String>,
    ig_id: String,
    ig_name: String,
    mode: String,
    is_recurring: bool,
    recurrence_type: Option<String>,
    recurrence: Option<i32>,
    meet_place: String,
    circle_id: String,
    meet_time: String,
    meet_link: Option<String>,
    is_started: bool,
    is_ended: bool,
    created_by: Option<String>,
}

/// The rows of a circle's meetings or the caller's feed, at `now`.
pub fn min_rows(rows: Vec<Listed>, viewer: &Viewer, now: NaiveDateTime) -> Vec<MinRow> {
    rows.into_iter()
        .map(|r| {
            let attending = viewer.attending.get(&r.id).copied();
            let meet_link = viewer.link(&r);
            MinRow {
                is_rsvp: attending.is_some(),
                is_joined: attending == Some(true),
                can_remove_rsvp: attending == Some(false) && time::rsvp_open(r.meet_time, now),
                coord_x: coord(r.coord_x),
                coord_y: coord(r.coord_y),
                meet_time: drf_datetime(r.meet_time),
                is_started: time::started(r.meet_time, now),
                is_ended: time::ended(r.meet_time, r.duration, now),
                meet_link,
                id: r.id,
                title: r.title,
                description: r.description,
                org: r.org,
                ig_id: r.ig_id,
                ig_name: r.ig_name,
                mode: r.mode,
                is_recurring: r.is_recurring,
                recurrence_type: r.recurrence_type,
                recurrence: r.recurrence,
                meet_place: r.meet_place,
                circle_id: r.circle_id,
                attendees_count: r.attendees_count,
                created_by: r.created_by,
                created_by_id: r.created_by_id,
            }
        })
        .collect()
}

/// The rows of the public feed, at `now`.
pub fn public_rows(rows: Vec<Listed>, viewer: &Viewer, now: NaiveDateTime) -> Vec<PublicRow> {
    rows.into_iter()
        .map(|r| {
            let meet_link = viewer.link(&r);
            PublicRow {
                meet_time: drf_datetime(r.meet_time),
                is_started: time::started(r.meet_time, now),
                is_ended: time::ended(r.meet_time, r.duration, now),
                meet_link,
                id: r.id,
                title: r.title,
                description: r.description,
                org: r.org,
                ig_id: r.ig_id,
                ig_name: r.ig_name,
                mode: r.mode,
                is_recurring: r.is_recurring,
                recurrence_type: r.recurrence_type,
                recurrence: r.recurrence,
                meet_place: r.meet_place,
                circle_id: r.circle_id,
                created_by: r.created_by,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(link: Option<&str>) -> Listed {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).and_then(|d| d.and_hms_opt(10, 0, 0)).unwrap();
        Listed {
            id: "m1".into(),
            title: "T".into(),
            description: "D".into(),
            org: None,
            ig_id: "g".into(),
            ig_name: "G".into(),
            mode: "online".into(),
            is_recurring: false,
            recurrence_type: None,
            recurrence: None,
            meet_place: "Zoom".into(),
            circle_id: "c1".into(),
            coord_x: 0.0,
            coord_y: 0.0,
            meet_time: t,
            meet_link: link.map(str::to_owned),
            duration: 2,
            created_by: Some("Lead".into()),
            created_by_id: "u-lead".into(),
            circle_creator: "u-creator".into(),
            attendees_count: 3,
        }
    }

    #[test]
    fn the_link_is_for_members_and_the_circle_creator_only() {
        let r = row(Some("https://meet.example/x"));
        let anon = Viewer::default();
        assert_eq!(anon.link(&r), None);
        let stranger = Viewer { user: Some("u-x".into()), ..Viewer::default() };
        assert_eq!(stranger.link(&r), None);
        let creator = Viewer { user: Some("u-creator".into()), ..Viewer::default() };
        assert_eq!(creator.link(&r).as_deref(), Some("https://meet.example/x"));
        let member =
            Viewer { user: Some("u-m".into()), circles: HashSet::from(["c1".to_owned()]), ..Viewer::default() };
        assert_eq!(member.link(&r).as_deref(), Some("https://meet.example/x"));
    }

    #[test]
    fn min_rows_read_the_callers_attendance_and_leave_out_a_missing_org() {
        let now = row(None).meet_time - chrono::Duration::hours(1);
        let v = Viewer {
            user: Some("u-m".into()),
            attending: HashMap::from([("m1".to_owned(), false)]),
            ..Viewer::default()
        };
        let out = serde_json::to_value(min_rows(vec![row(None)], &v, now)).unwrap();
        assert_eq!(out[0]["is_rsvp"], true);
        assert_eq!(out[0]["is_joined"], false);
        assert_eq!(out[0]["can_remove_rsvp"], true);
        assert_eq!(out[0]["is_started"], false);
        assert_eq!(out[0]["meet_time"], "2026-12-25T10:00:00Z");
        assert!(out[0].get("org").is_none());
        let keys: Vec<&str> = out[0].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys[..4], ["id", "title", "description", "ig_id"]);
        let joined = Viewer { attending: HashMap::from([("m1".to_owned(), true)]), ..v };
        let out = serde_json::to_value(min_rows(vec![row(None)], &joined, now)).unwrap();
        assert_eq!((out[0]["is_joined"].clone(), out[0]["can_remove_rsvp"].clone()), (true.into(), false.into()));
    }

    #[test]
    fn public_rows_have_djangos_keys() {
        let mut r = row(None);
        r.org = Some("Campus".into());
        let now = r.meet_time + chrono::Duration::hours(3);
        let out = serde_json::to_value(public_rows(vec![r], &Viewer::default(), now)).unwrap();
        let keys: Vec<&str> = out[0].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "id",
                "title",
                "description",
                "org",
                "ig_id",
                "ig_name",
                "mode",
                "is_recurring",
                "recurrence_type",
                "recurrence",
                "meet_place",
                "circle_id",
                "meet_time",
                "meet_link",
                "is_started",
                "is_ended",
                "created_by"
            ]
        );
        assert_eq!((out[0]["is_started"].clone(), out[0]["is_ended"].clone()), (true.into(), true.into()));
    }
}
