//! `EventWriteSerializer` (`serializers.py`): the create and edit body,
//! checked field by field in the serializer's order with DRF's messages,
//! then the cross-field rules (`validate`).
//!
//! `min_karma` may not be negative: the column is unsigned, so Django
//! failed with a 500 (W4-EVT-26).

pub mod links;
pub mod save;

use chrono::NaiveDateTime;
use platform::form::{self, CharSpec, Errors, REQUIRED};
use serde_json::{Map, Value};
use sqlx::MySqlConnection;

use super::meta::{EVENT_SCOPES, EVENT_TYPES};
use crate::rows::EventRow;

/// A choice list: value and label.
type Choices = &'static [(&'static str, &'static str)];

/// `Event.VenueType`.
const VENUE_TYPES: Choices = &[("physical", "Physical"), ("online", "Online"), ("hybrid", "Hybrid")];
/// `Event.Scope`.
const SCOPES: Choices = &[
    ("global", "Global"),
    ("campus", "Campus"),
    ("ig", "Interest Group"),
    ("campus_ig", "Campus IG"),
    ("company", "Company"),
];
/// `Event.OrganiserType`.
const ORGANISER_TYPES: Choices = &[
    ("global_ig", "Global IG"),
    ("campus_ig", "Campus IG"),
    ("campus", "Campus"),
    ("company", "Company"),
    ("admin", "Admin"),
    ("partner", "Partner"),
];

/// How a field is read.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Char(CharSpec),
    Choice(Choices),
    /// A related row: its table.
    Pk(&'static str),
    Time {
        null: bool,
    },
    Int {
        null: bool,
        max: i64,
    },
    Bool,
    Json,
}

/// A nullable text column with no length limit.
const TEXT: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };

/// `(name, kind, required)` in `Meta.fields` order.
const FIELDS: [(&str, Kind, bool); 30] = [
    ("title", Kind::Char(CharSpec::text(200)), true),
    ("description", Kind::Char(TEXT), false),
    ("cover_image", Kind::Char(CharSpec::optional(512)), false),
    ("banner_image", Kind::Char(CharSpec::optional(512)), false),
    ("category", Kind::Pk("categories"), false),
    ("start_datetime", Kind::Time { null: false }, true),
    ("end_datetime", Kind::Time { null: false }, true),
    ("registration_url", Kind::Char(CharSpec::optional(500)), false),
    ("registration_deadline", Kind::Time { null: true }, false),
    ("min_karma", Kind::Int { null: true, max: i64::MAX }, false),
    ("venue_type", Kind::Choice(VENUE_TYPES), false),
    ("venue_address", Kind::Char(CharSpec::optional(300)), false),
    ("venue_city", Kind::Char(CharSpec::optional(100)), false),
    ("venue_maps_url", Kind::Char(CharSpec::optional(500)), false),
    ("venue_online_link", Kind::Char(CharSpec::optional(500)), false),
    ("venue_platform", Kind::Char(CharSpec::optional(100)), false),
    ("scope", Kind::Choice(SCOPES), false),
    ("scope_org", Kind::Pk("organization"), false),
    ("scope_ig", Kind::Pk("interest_group"), false),
    ("scope_ci_id", Kind::Char(CharSpec::optional(36)), false),
    ("organiser_type", Kind::Choice(ORGANISER_TYPES), false),
    ("organiser_ig", Kind::Pk("interest_group"), false),
    ("organiser_org", Kind::Pk("organization"), false),
    ("organiser_ci_id", Kind::Char(CharSpec::optional(36)), false),
    ("is_collaboration", Kind::Bool, false),
    ("is_featured", Kind::Bool, false),
    ("tags", Kind::Json, false),
    ("user_limit", Kind::Int { null: false, max: 2_147_483_647 }, false),
    ("event_scope", Kind::Choice(&EVENT_SCOPES), false),
    ("event_type", Kind::Choice(&EVENT_TYPES), false),
];

/// A checked value.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    /// Text, a related row's id, or a choice.
    Text(Option<String>),
    /// A naive UTC datetime.
    Time(Option<NaiveDateTime>),
    /// An integer.
    Int(Option<i64>),
    /// A flag.
    Bool(bool),
    /// JSON (`tags`).
    Json(Value),
}

impl Val {
    /// The text, for text values.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => t.as_deref(),
            _ => None,
        }
    }
}

/// The checked fields that were sent, in the serializer's order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft(pub Vec<(&'static str, Val)>);

impl Draft {
    /// A field's value, if sent.
    pub fn get(&self, name: &str) -> Option<&Val> {
        self.0.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
    }

    /// Sets a field (`payload[name] = value`), keeping its place.
    pub fn set(&mut self, name: &'static str, value: Val) {
        match self.0.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = value,
            None => self.0.push((name, value)),
        }
    }

    /// Drops a field, as if it was not sent.
    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(n, _)| *n != name);
    }
}

/// The column of a field (`category` is `category_id`).
///
/// ```
/// assert_eq!(events::dash::form::column("scope_org"), "scope_org_id");
/// assert_eq!(events::dash::form::column("scope_ci_id"), "scope_ci_id");
/// ```
pub fn column(name: &str) -> String {
    match name {
        "category" | "scope_org" | "scope_ig" | "organiser_ig" | "organiser_org" => format!("{name}_id"),
        other => other.to_owned(),
    }
}

/// A `ChoiceField` value (`"x" is not a valid choice.`).
fn choice(v: &Value, choices: Choices) -> Result<Option<String>, String> {
    if v.is_null() {
        return Err(form::NULL.into());
    }
    let text = platform::py::to_str(v);
    if choices.iter().any(|(c, _)| *c == text) {
        Ok(Some(text))
    } else {
        Err(format!("\"{text}\" is not a valid choice."))
    }
}

/// One field's value, before its own `validate_<field>`.
async fn read(conn: &mut MySqlConnection, kind: Kind, v: &Value) -> sqlx::Result<Result<Val, String>> {
    Ok(match kind {
        Kind::Char(spec) => form::char_field(v, &spec).map(Val::Text),
        Kind::Choice(list) => choice(v, list).map(Val::Text),
        Kind::Pk(table) => form::primary_key_field(&mut *conn, table, v, true).await?.map(Val::Text),
        Kind::Time { null: true } if v.is_null() => Ok(Val::Time(None)),
        Kind::Time { .. } if v.is_null() => Err(form::NULL.into()),
        Kind::Time { .. } => form::datetime_field(v).map(|t| Val::Time(Some(t))),
        Kind::Int { null: true, .. } if v.is_null() => Ok(Val::Int(None)),
        Kind::Int { .. } if v.is_null() => Err(form::NULL.into()),
        Kind::Int { max, .. } => form::integer_field(v, Some(0), Some(max)).map(|n| Val::Int(Some(n))),
        Kind::Bool => form::boolean_field(v, false).map(|b| Val::Bool(b.unwrap_or(false))),
        Kind::Json => Ok(Val::Json(v.clone())),
    })
}

/// A field's own check (`validate_<field>`) on its value.
async fn own_check(
    conn: &mut MySqlConnection,
    name: &str,
    val: &Val,
    instance: Option<&EventRow>,
) -> sqlx::Result<Option<String>> {
    let text = val.text().unwrap_or("");
    let unchanged = |stored: &Option<String>| instance.is_some() && stored.as_deref() == val.text();
    Ok(match name {
        "registration_url"
            if instance.is_some_and(|e| unchanged(&e.registration_url)) && links::grandfathered(text) =>
        {
            None
        }
        "registration_url" => links::full_url_error(text, links::REGISTRATION_EXAMPLE),
        "venue_online_link"
            if instance.is_some_and(|e| unchanged(&e.venue_online_link)) && links::grandfathered(text) =>
        {
            None
        }
        "venue_online_link" => links::full_url_error(text, links::ONLINE_EXAMPLE),
        "venue_maps_url" => links::maps_error(text),
        "category" if !text.is_empty() => {
            let event: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM categories WHERE id = ? AND entity_type = 'event')")
                    .bind(text)
                    .fetch_one(conn)
                    .await?;
            (!event).then(|| {
                "Invalid category: must be an event category. Use GET /events/meta/categories/ to list valid options.".into()
            })
        }
        _ => None,
    })
}

/// The cross-field rules (`validate`): the first refusal, as `(field, text)`.
fn cross_check(d: &Draft, instance: Option<&EventRow>) -> Option<(&'static str, String)> {
    let time = |name: &str, stored: Option<NaiveDateTime>| match d.get(name) {
        Some(Val::Time(Some(t))) => Some(*t),
        _ => stored,
    };
    let start = time("start_datetime", instance.map(|e| e.start_datetime));
    let end = time("end_datetime", instance.map(|e| e.end_datetime));
    if let (Some(start), Some(end)) = (start, end) {
        if end.date() < start.date() {
            return Some(("end_datetime", "End date cannot be before the start date.".into()));
        }
        if end.date() == start.date() && end <= start {
            return Some(("end_datetime", "For same-day events, end time must be after start time.".into()));
        }
    }
    let sent = |name: &str| d.get(name).and_then(Val::text).filter(|t| !t.is_empty());
    if instance.is_none() && sent("event_scope").is_none() {
        let allowed: Vec<&str> = EVENT_SCOPES.iter().map(|(v, _)| *v).collect();
        return Some(("event_scope", format!("This field is required. Allowed values: {}.", allowed.join(", "))));
    }
    let pick = |name: &str, stored: Option<&str>| match d.get(name) {
        Some(v) => v.text().map(str::to_owned),
        None => stored.map(str::to_owned),
    };
    let organiser_type = pick("organiser_type", instance.map(|e| e.organiser_type.as_str()));
    let scope = pick("scope", instance.map(|e| e.scope.as_str()));
    if organiser_type.as_deref() == Some("campus") && scope.as_deref() == Some("campus") {
        let organiser_org = pick("organiser_org", instance.and_then(|e| e.organiser_org_id.as_deref()));
        let scope_org = pick("scope_org", instance.and_then(|e| e.scope_org_id.as_deref()));
        if scope_org != organiser_org {
            return Some(("scope_org", "Campus scoped events can only target the organiser's own campus.".into()));
        }
    }
    None
}

/// Checks `payload` as `EventWriteSerializer(instance, data=payload,
/// partial=partial)` does: the field errors in field order, or the first
/// cross-field refusal, or the checked fields.
///
/// # Errors
/// A failed query.
pub async fn check(
    conn: &mut MySqlConnection,
    payload: &Map<String, Value>,
    instance: Option<&EventRow>,
    partial: bool,
) -> sqlx::Result<Result<Draft, Errors>> {
    let mut errors = Errors::default();
    let mut draft = Draft::default();
    for (name, kind, required) in FIELDS {
        let Some(v) = payload.get(name) else {
            if required && !partial {
                errors.add(name, REQUIRED);
            }
            continue;
        };
        let val = match read(conn, kind, v).await? {
            Ok(val) => val,
            Err(e) => {
                errors.add(name, e);
                continue;
            }
        };
        match own_check(conn, name, &val, instance).await? {
            Some(e) => errors.add(name, e),
            None => draft.0.push((name, val)),
        }
    }
    if !errors.is_empty() {
        return Ok(Err(errors));
    }
    if let Some((field, text)) = cross_check(&draft, instance) {
        errors.add(field, text);
        return Ok(Err(errors));
    }
    Ok(Ok(draft))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
