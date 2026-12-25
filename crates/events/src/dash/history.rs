//! The edit history of an event: `events_log` rows written as Django's
//! `log_event_action` writes them (`event_logger.py`), and read back as
//! `EventLogSerializer` shows them (`serializers.py`).
//!
//! A row's `changed_fields` is `{action, changes?, details?}`; `changes`
//! maps a field label ([`label`]) to `{from, to}`. The summary is looked up
//! with the action casefolded, so every action gets its own text (W4-EVT-4:
//! Django's lowercase keys never matched the uppercase actions it stored),
//! and a create is logged as `EVENT_CREATED` (Django logged nothing).

use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

/// The actions (`EventLog.Action`).
pub mod action {
    /// Created.
    pub const CREATED: &str = "EVENT_CREATED";
    /// Edited.
    pub const UPDATED: &str = "EVENT_UPDATED";
    /// Submitted for review or published.
    pub const PUBLISHED: &str = "EVENT_PUBLISHED";
    /// Cancelled.
    pub const CANCELLED: &str = "EVENT_CANCELLED";
    /// Featured.
    pub const FEATURED: &str = "EVENT_FEATURED";
    /// No longer featured.
    pub const UNFEATURED: &str = "EVENT_UNFEATURED";
    /// Approved at a review tier.
    pub const APPROVED: &str = "EVENT_APPROVED";
    /// Rejected at a review tier.
    pub const REJECTED: &str = "EVENT_REJECTED";
    /// A co-owner added.
    pub const CO_OWNER_ADDED: &str = "CO_OWNER_ADDED";
    /// A co-owner removed.
    pub const CO_OWNER_REMOVED: &str = "CO_OWNER_REMOVED";
    /// A collaborator invited.
    pub const COLLAB_INVITED: &str = "COLLABORATOR_INVITED";
    /// An invite accepted.
    pub const COLLAB_ACCEPTED: &str = "COLLABORATOR_ACCEPTED";
    /// An invite rejected.
    pub const COLLAB_REJECTED: &str = "COLLABORATOR_REJECTED";
    /// A collaborator removed.
    pub const COLLAB_REMOVED: &str = "COLLABORATOR_REMOVED";
}

/// `FIELD_LABELS`.
const LABELS: &[(&str, &str)] = &[
    ("title", "Title"),
    ("description", "Description"),
    ("cover_image", "Cover Image"),
    ("banner_image", "Banner Image"),
    ("category", "Category"),
    ("category_id", "Category"),
    ("start_datetime", "Start Date & Time"),
    ("end_datetime", "End Date & Time"),
    ("registration_url", "Registration URL"),
    ("registration_deadline", "Registration Deadline"),
    ("min_karma", "Minimum Karma"),
    ("venue_type", "Venue Type"),
    ("venue_address", "Venue Address"),
    ("venue_city", "Venue City"),
    ("venue_maps_url", "Venue Maps URL"),
    ("venue_online_link", "Online Link"),
    ("venue_platform", "Online Platform"),
    ("scope", "Event Scope"),
    ("scope_org", "Scope Campus / Company"),
    ("scope_org_id", "Scope Campus / Company"),
    ("scope_ig", "Scope Interest Group"),
    ("scope_ig_id", "Scope Interest Group"),
    ("scope_ci_id", "Scope Campus-IG"),
    ("organiser_type", "Organiser Type"),
    ("organiser_ig", "Organiser IG"),
    ("organiser_ig_id", "Organiser IG"),
    ("organiser_org", "Organiser Campus / Company"),
    ("organiser_org_id", "Organiser Campus / Company"),
    ("organiser_ci_id", "Organiser Campus-IG"),
    ("is_collaboration", "Collaboration Event"),
    ("is_featured", "Featured"),
    ("tags", "Tags"),
    ("user_limit", "User Limit"),
    ("status", "Status"),
    ("deleted_at", "Cancelled At"),
];

/// Python `str.title()` for ASCII text: each run of letters starts upper
/// case, the rest lower case.
///
/// ```
/// use events::dash::history::py_title;
/// assert_eq!(py_title("event type"), "Event Type");
/// assert_eq!(py_title("CO OWNER x2y"), "Co Owner X2Y");
/// ```
pub fn py_title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_letter = false;
    for c in text.chars() {
        let letter = c.is_alphabetic();
        out.extend(if letter && !prev_letter {
            c.to_uppercase().collect::<Vec<_>>()
        } else {
            c.to_lowercase().collect()
        });
        prev_letter = letter;
    }
    out
}

/// The label of a field in `changes`.
///
/// ```
/// use events::dash::history::label;
/// assert_eq!(label("scope_org"), "Scope Campus / Company");
/// assert_eq!(label("event_type"), "Event Type");
/// ```
pub fn label(field: &str) -> String {
    LABELS
        .iter()
        .find(|(f, _)| *f == field)
        .map_or_else(|| py_title(&field.replace('_', " ")), |(_, l)| (*l).to_owned())
}

/// `{"from": .., "to": ..}`.
pub fn change(from: Value, to: Value) -> Value {
    let mut pair = Map::new();
    pair.insert("from".into(), from);
    pair.insert("to".into(), to);
    Value::Object(pair)
}

/// A related row as `_serialize_value` writes a model instance: its id and
/// Django's default `str()`, `"<Model> object (<id>)"`.
///
/// ```
/// use events::dash::history::model_value;
/// assert_eq!(model_value("Organization", Some("o1")), serde_json::json!({"id": "o1", "name": "Organization object (o1)"}));
/// assert_eq!(model_value("Organization", None), serde_json::Value::Null);
/// ```
pub fn model_value(model: &str, id: Option<&str>) -> Value {
    id.map_or(Value::Null, |id| json!({ "id": id, "name": format!("{model} object ({id})") }))
}

/// The `changed_fields` payload: `changes` and `details` only when not
/// empty.
///
/// ```
/// use events::dash::history::payload;
/// use serde_json::json;
/// assert_eq!(payload("EVENT_CANCELLED", None, Some(json!({}))), json!({"action": "EVENT_CANCELLED"}));
/// assert_eq!(payload("X", Some(json!({"A": 1})), None), json!({"action": "X", "changes": {"A": 1}}));
/// ```
pub fn payload(action: &str, changes: Option<Value>, details: Option<Value>) -> Value {
    let mut p = Map::new();
    p.insert("action".into(), Value::String(action.to_owned()));
    for (key, v) in [("changes", changes), ("details", details)] {
        if let Some(v) = v.filter(platform::py::truthy) {
            p.insert(key.into(), v);
        }
    }
    Value::Object(p)
}

/// Writes one `events_log` row.
///
/// # Errors
/// A failed insert.
pub async fn write(
    conn: &mut MySqlConnection,
    event_id: &str,
    user_id: &str,
    action: &str,
    changes: Option<Value>,
    details: Option<Value>,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO events_log (id, event_id, edited_by, changed_fields, edited_at) VALUES (?, ?, ?, ?, ?)")
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(event_id)
        .bind(user_id)
        .bind(payload(action, changes, details).to_string())
        .bind(platform::time::now_micros())
        .execute(conn)
        .await?;
    Ok(())
}

/// The text of a detail, `""` when missing (`d.get(key, '')`).
fn text<'a>(d: &'a Value, key: &str) -> std::borrow::Cow<'a, str> {
    match d.get(key) {
        Some(Value::String(s)) => s.as_str().into(),
        Some(v) => platform::py::to_str(v).into(),
        None => "".into(),
    }
}

/// `EventLogSerializer.get_summary`, with the action casefolded.
///
/// ```
/// use events::dash::history::summary;
/// use serde_json::json;
/// let none = json!({});
/// assert_eq!(summary("EVENT_UPDATED", &json!({"Title": {}, "Tags": {}}), &none), "Updated: Title, Tags");
/// assert_eq!(summary("EVENT_APPROVED", &json!({"Status": {"to": "published"}}), &none), "Event approved → published");
/// assert_eq!(summary("CO_OWNER_ADDED", &none, &none), "Co-owner added");
/// assert_eq!(summary("COLLABORATOR_REJECTED", &none, &json!({"name": "X"})), "Collaborator rejected the invite: X");
/// assert_eq!(summary("SOMETHING_ELSE", &none, &none), "Something Else");
/// ```
pub fn summary(action: &str, changes: &Value, details: &Value) -> String {
    let d = details;
    let who = if d.get("entity_type").is_some() { text(d, "entity_type") } else { "Collaborator".into() };
    let name = text(d, "name");
    match action.to_lowercase().as_str() {
        "event_created" => "Event created".into(),
        "event_updated" => match changes.as_object().filter(|c| !c.is_empty()) {
            Some(c) => format!("Updated: {}", c.keys().map(String::as_str).collect::<Vec<_>>().join(", ")),
            None => "Event updated".into(),
        },
        "event_published" => {
            format!("Event submitted for approval → {}", text(d, "new_status")).trim_end_matches([' ', '→']).into()
        }
        "event_cancelled" => "Event cancelled".into(),
        "event_approved" => {
            let to = changes.get("Status").map_or_else(String::new, |s| text(s, "to").into_owned());
            format!("Event approved → {to}").trim_end_matches([' ', '→']).into()
        }
        "event_rejected" => {
            let reason = d.get("reason").map_or_else(|| "no reason given".into(), |_| text(d, "reason").into_owned());
            format!("Event rejected — {reason}")
        }
        "event_featured" => "Event marked as featured".into(),
        "event_unfeatured" => "Event removed from featured".into(),
        "co_owner_added" => format!("Co-owner added: {name}").trim_end_matches([':', ' ']).into(),
        "co_owner_removed" => format!("Co-owner removed: {name}").trim_end_matches([':', ' ']).into(),
        "collaborator_invited" => format!("{who} invited: {name}").trim_end_matches([':', ' ']).into(),
        "collaborator_accepted" => format!("{who} accepted the invite: {name}").trim_end_matches([':', ' ']).into(),
        "collaborator_rejected" => format!("{who} rejected the invite: {name} — {}", text(d, "reason"))
            .trim_end_matches([' ', '—', ':'])
            .into(),
        "collaborator_removed" => format!("{who} removed: {name}").trim_end_matches([':', ' ']).into(),
        _ => py_title(&action.replace('_', " ")),
    }
}

/// One history entry as the manage detail shows it, from a row's
/// `changed_fields` (any shape: a legacy list reads as `{}`).
///
/// ```
/// use events::dash::history::entry_fields;
/// use serde_json::json;
/// let (action, changes, details) = entry_fields(&json!(["legacy"]));
/// assert_eq!((action.as_str(), changes, details), ("event_updated", json!({}), json!(null)));
/// ```
pub fn entry_fields(changed_fields: &Value) -> (String, Value, Value) {
    let empty = Map::new();
    let cf = changed_fields.as_object().unwrap_or(&empty);
    let action = cf.get("action").map_or_else(|| "event_updated".to_owned(), platform::py::to_str);
    let changes = cf.get("changes").cloned().unwrap_or_else(|| json!({}));
    let details = cf.get("details").cloned().unwrap_or(Value::Null);
    (action, changes, details)
}
