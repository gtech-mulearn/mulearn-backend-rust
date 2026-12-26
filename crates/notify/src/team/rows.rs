//! One announcement as the team tools show it (Django's
//! `BroadcastNotificationAdminSerializer`) and as the activity log
//! snapshots it (`audit.snapshot_broadcast`).
//!
//! Django looked up each row's target name with one query per row, inside
//! a bare `except` (W2-NTF-7). Here [`Names::load`] reads every name a list
//! needs in at most three queries.

use std::collections::{BTreeSet, HashMap};

use chrono::NaiveDateTime;
use platform::sql::{IDS, fetch_in};
use platform::time::{drf_datetime, py_isoformat_utc};
use serde_json::{Map, Value, json};
use sqlx::{FromRow, MySqlConnection};

use crate::ids::NotifId;

/// The columns a row needs, the creator's name joined (alias `b`).
pub const SELECT: &str = "SELECT b.id, b.title, b.description, b.url, b.target_type, b.target_id, b.notif_type, \
     b.created_by, u.full_name AS created_by_name, b.created_at, b.expires_at \
     FROM broadcast_notification b LEFT JOIN `user` u ON u.id = b.created_by";

/// Django's list order: newest first, the id breaking ties.
pub const ORDER: &str = "b.created_at DESC, b.id DESC";

/// One `broadcast_notification` row.
#[derive(Debug, Clone, FromRow)]
pub struct BroadcastRow {
    /// As stored: 32 hex digits, or hyphenated for a legacy row.
    pub id: String,
    /// Headline.
    pub title: String,
    /// Body.
    pub description: String,
    /// Link, if any.
    pub url: Option<String>,
    /// Audience kind.
    pub target_type: String,
    /// Audience id; `None` for `global`.
    pub target_id: Option<String>,
    /// Producer type; `None` for the legacy create route.
    pub notif_type: Option<String>,
    /// Writing account.
    pub created_by: String,
    /// That account's name.
    pub created_by_name: Option<String>,
    /// Written at (naive UTC).
    pub created_at: NaiveDateTime,
    /// Hidden from feeds after (naive UTC).
    pub expires_at: NaiveDateTime,
}

/// Django's `broadcast_source`: where an announcement came from.
///
/// ```
/// use notify::team::rows::source;
/// assert_eq!(source(Some("ADMIN_BROADCAST"), "global"), "team");
/// assert_eq!(source(None, "global"), "team");
/// assert_eq!(source(None, "campus"), "learning_circle");
/// assert_eq!(source(None, "interest_group"), "project");
/// assert_eq!(source(None, "campus_ig"), "system");
/// assert_eq!(source(Some("EVENT_CREATED"), "event_interest"), "event");
/// assert_eq!(source(Some("LC_MEETING"), "campus"), "learning_circle");
/// assert_eq!(source(Some("MEDIA_SHOW"), "global"), "system");
/// ```
pub fn source(notif_type: Option<&str>, target_type: &str) -> &'static str {
    match notif_type {
        Some("ADMIN_BROADCAST") => "team",
        None => match target_type {
            "global" => "team",
            "campus" => "learning_circle",
            "interest_group" => "project",
            _ => "system",
        },
        Some(t) if t.starts_with("EVENT_") => "event",
        Some(t) if t.starts_with("LC_") => "learning_circle",
        Some(_) => "system",
    }
}

/// Every value [`source`] gives, in Django's `BROADCAST_SOURCES` order.
pub const SOURCES: [&str; 5] = ["team", "learning_circle", "event", "project", "system"];

/// [`source`] in SQL, on alias `b`, branch for branch. Each comparison is
/// byte for byte, as Rust compares: the column collation ignores case, so
/// a plain `=` would file a row under one source in the filter and show
/// another (Django's `broadcast_source_q` matched an `admin_broadcast` type,
/// or a `GLOBAL` target with no type, as a team row that `broadcast_source`
/// labels `system`, W2-NTF-40). `_` is escaped, so `EVENTS` is no event row.
pub const SOURCE_SQL: &str = "(CASE WHEN CAST(b.notif_type AS BINARY) = 'ADMIN_BROADCAST' THEN 'team' \
     WHEN b.notif_type IS NULL THEN (CASE CAST(b.target_type AS BINARY) WHEN 'global' THEN 'team' \
     WHEN 'campus' THEN 'learning_circle' WHEN 'interest_group' THEN 'project' ELSE 'system' END) \
     WHEN CAST(b.notif_type AS BINARY) LIKE 'EVENT\\_%' THEN 'event' \
     WHEN CAST(b.notif_type AS BINARY) LIKE 'LC\\_%' THEN 'learning_circle' ELSE 'system' END)";

impl BroadcastRow {
    /// The id as Django shows it: hyphenated.
    pub fn shown_id(&self) -> String {
        NotifId::shown(&self.id)
    }

    /// [`source`] of this row.
    pub fn source(&self) -> &'static str {
        source(self.notif_type.as_deref(), &self.target_type)
    }

    /// The admin row: `{id, title, description, url, target_type,
    /// target_id, target_details, source, created_by, created_by_name,
    /// created_at, expires_at}`.
    pub fn admin_json(&self, names: &Names) -> Value {
        json!({
            "id": self.shown_id(),
            "title": self.title,
            "description": self.description,
            "url": self.url,
            "target_type": self.target_type,
            "target_id": self.target_id,
            "target_details": {"type": self.target_type, "name": names.label(self)},
            "source": self.source(),
            "created_by": self.created_by,
            "created_by_name": self.created_by_name,
            "created_at": drf_datetime(self.created_at),
            "expires_at": drf_datetime(self.expires_at),
        })
    }

    /// `audit.snapshot_broadcast`: the row as the activity log stores it.
    pub fn snapshot(&self) -> Map<String, Value> {
        let Value::Object(map) = json!({
            "id": self.shown_id(),
            "title": self.title,
            "description": self.description,
            "url": self.url,
            "target_type": self.target_type,
            "target_id": self.target_id,
            "notif_type": self.notif_type,
            "created_by_id": self.created_by,
            "created_at": py_isoformat_utc(self.created_at),
            "expires_at": py_isoformat_utc(self.expires_at),
        }) else {
            unreachable!("a json! object is an object")
        };
        map
    }
}

/// Target names for a set of rows, keyed by (target type, lower-case id):
/// the lookups compare ids without case, as MySQL does.
#[derive(Debug, Default)]
pub struct Names(HashMap<(&'static str, String), Value>);

#[derive(FromRow)]
struct Named {
    id: String,
    name: Option<String>,
}

/// One target type's lookup: the key it is stored under and its SQL.
const LOOKUPS: [(&str, &[&str], &str); 3] = [
    ("campus", &["campus"], "SELECT id, title AS name FROM organization WHERE id IN ({ids})"),
    ("interest_group", &["interest_group"], "SELECT id, name FROM interest_group WHERE id IN ({ids})"),
    ("event", &["event_interest", "event_coowners"], "SELECT id, title AS name FROM events WHERE id IN ({ids})"),
];

/// The chapter lookup: `"{campus} — {group}"`.
const CHAPTERS: &str = "SELECT c.id, CONCAT(o.title, ' — ', i.name) AS name FROM campus_ig_chapter c \
     JOIN organization o ON o.id = c.org_id JOIN interest_group i ON i.id = c.ig_id WHERE c.id IN ({ids})";

impl Names {
    /// Every name `rows` show, one query per target type present.
    ///
    /// # Errors
    /// A failed query.
    pub async fn load(conn: &mut MySqlConnection, rows: &[BroadcastRow]) -> sqlx::Result<Self> {
        let mut names = HashMap::new();
        let lookups = LOOKUPS.iter().copied().chain([("campus_ig", &["campus_ig"][..], CHAPTERS)]);
        for (key, types, sql) in lookups {
            let ids: BTreeSet<&str> = rows
                .iter()
                .filter(|r| types.contains(&r.target_type.as_str()))
                .filter_map(|r| r.target_id.as_deref().filter(|id| !id.is_empty()))
                .collect();
            let ids: Vec<&str> = ids.into_iter().collect();
            debug_assert!(sql.contains(IDS));
            let found: Vec<Named> = fetch_in(&mut *conn, sql, &[], &ids).await?;
            for n in found {
                names.insert((key, n.id.to_lowercase()), n.name.map_or(Value::Null, Value::String));
            }
        }
        Ok(Self(names))
    }

    /// `target_details.name` of `row`.
    pub fn label(&self, row: &BroadcastRow) -> Value {
        let tid = match row.target_id.as_deref() {
            _ if row.target_type == "global" => return Value::from("Global (All Users)"),
            None | Some("") => return Value::Null,
            Some(tid) => tid,
        };
        let (key, unknown) = match row.target_type.as_str() {
            "campus" => ("campus", "Unknown Campus"),
            "interest_group" => ("interest_group", "Unknown IG"),
            "campus_ig" => ("campus_ig", "Unknown Chapter"),
            "event_interest" | "event_coowners" => ("event", "Unknown Event"),
            _ => return Value::from(tid),
        };
        self.0.get(&(key, tid.to_lowercase())).cloned().unwrap_or_else(|| Value::from(format!("{unknown} ({tid})")))
    }
}
