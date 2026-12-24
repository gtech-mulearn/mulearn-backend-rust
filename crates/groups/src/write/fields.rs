//! A group write's body, checked in Django's order: the people's μIDs
//! (`_validate_muids`), the image ids (`_pop_ig_images`), the strict field
//! list, then the serializer's fields (`InterestGroupCreateUpdateSerializer`
//! for create and edit, `InterestGroupRequestSerializer` for requests).
//!
//! JSON values sent for the text columns that hold JSON are stored as
//! Python's `json.dumps` text, as Django stores them; a string is stored as
//! sent. Changes from Django:
//! - the μIDs in `leads`, `mentors` and `thinktank` are stored as the user
//!   table spells them, so a lead typed in another case still shows
//!   (W2-IGA-17), and a plain μID string in those lists is checked too;
//! - a people list names at most 100 people (W2-IGA-62);
//! - `category` must be a cluster (W2-IGA-15);
//! - an edit cannot change `status` (owner ruling Q5: review, activate and
//!   deactivate do);
//! - `created_by` and `updated_by` are taken and ignored: the writer is
//!   always the caller and the creator never changes (W2-IGA-43).

use std::collections::{HashMap, HashSet};

use platform::envelope::ApiError;
use platform::form::{Body, CharSpec, Errors, REQUIRED, char_field};
use platform::media_attach::{IG_COVER, IG_ICON, Purpose, parse_media_ids};
use platform::py;
use platform::search::fold;
use serde_json::Value;
use sqlx::MySqlPool;

/// The clusters a group belongs to (Django `InterestGroupCluster`).
pub const CATEGORIES: [&str; 5] = ["maker", "coder", "creative", "manager", "others"];
/// A group's statuses.
pub const STATUSES: [&str; 5] = ["active", "inactive", "requested", "cancelled", "rejected"];
/// The lists of people, by μID.
const PEOPLE: [&str; 3] = ["leads", "mentors", "thinktank"];
/// Text columns, in the serializer's order; the JSON ones hold `json.dumps`
/// text.
const TEXTS: [(&str, bool); 10] = [
    ("about", false),
    ("prerequisites", true),
    ("career_opportunities", true),
    ("resource", false),
    ("top_blogs", true),
    ("people_to_follow", true),
    ("leads", true),
    ("mentors", true),
    ("thinktank", true),
    ("office_hours", false),
];
const IMAGES: [(&str, Purpose); 2] = [("cover_media_id", IG_COVER), ("icon_media_id", IG_ICON)];
/// The text of an edit that changes the status.
pub const STATUS_FIXED: &str = "The status changes only through review, activate or deactivate.";

/// Which serializer reads the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// Creating or editing a group (Admins, IG Leads).
    Manage,
    /// A company's request for a new group.
    Request,
}

impl Form {
    /// The keys the body may hold.
    fn keys(self) -> Vec<&'static str> {
        let mut keys = vec!["name", "code", "category"];
        if self == Form::Manage {
            keys.push("status");
        }
        keys.extend(TEXTS.iter().map(|(k, _)| *k));
        if self == Form::Manage {
            keys.extend(["created_by", "updated_by"]);
        }
        keys.extend(IMAGES.iter().map(|(k, _)| *k));
        keys
    }
}

/// The group an edit changes, as the checks read it.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Current {
    /// Id.
    pub id: String,
    /// Name.
    pub name: String,
    /// Code.
    pub code: String,
    /// Category.
    pub category: String,
    /// Status.
    pub status: String,
    /// The `leads` text.
    pub leads: Option<String>,
}

/// The checked values to write.
#[derive(Debug, Default, PartialEq)]
pub struct Draft {
    /// New name.
    pub name: Option<String>,
    /// New code.
    pub code: Option<String>,
    /// New category.
    pub category: Option<String>,
    /// New status (create only).
    pub status: Option<String>,
    /// `(column, value)` of the text columns the body sent.
    pub texts: Vec<(&'static str, Option<String>)>,
    /// The image slots the body sent, with the value to attach.
    pub images: Vec<(Purpose, Value)>,
    /// The leads the body listed, by μID as stored.
    pub leads: Option<Vec<String>>,
    /// The mentors the body listed, by μID as stored.
    pub mentors: Option<Vec<String>>,
}

/// A refused body: one line, or field errors; or a failed query.
#[derive(Debug)]
pub enum Bad {
    /// `general_message=text`.
    Text(String),
    /// Field errors.
    Fields(Errors),
    /// The database failed.
    Db(sqlx::Error),
}

impl Bad {
    /// The error, with field errors as `general_message` (create) or as
    /// `message` (edit), as each Django view answers them.
    pub fn into_error(self, fields_as_general: bool) -> ApiError {
        match self {
            Bad::Text(text) => ApiError::bad(text),
            Bad::Fields(e) if fields_as_general => e.into_general_error(),
            Bad::Fields(e) => e.into_message_error(),
            Bad::Db(e) => e.into(),
        }
    }
}

impl From<sqlx::Error> for Bad {
    fn from(e: sqlx::Error) -> Self {
        Bad::Db(e)
    }
}

/// The most people one list may name: each is looked up, and the list is
/// stored whole in a TEXT column.
pub const MAX_PEOPLE: usize = 100;

/// The refusal of a people list longer than [`MAX_PEOPLE`].
fn too_long(key: &str, items: &[Value]) -> Option<String> {
    (items.len() > MAX_PEOPLE).then(|| format!("At most {MAX_PEOPLE} people in '{key}'"))
}

/// The items of a people list as Django reads them: a list, or a string
/// holding one; anything else is no list.
pub fn people_items(raw: &Value) -> Option<Vec<Value>> {
    if !py::truthy(raw) {
        return None;
    }
    let parsed = match raw {
        Value::String(s) => serde_json::from_str(s).ok()?,
        other => other.clone(),
    };
    match parsed {
        Value::Array(items) => Some(items),
        _ => None,
    }
}

/// The μID an item names: a `{muid}` object's truthy `muid`, or the item
/// itself when it is a string.
fn named(item: &Value) -> Option<&Value> {
    match item {
        Value::Object(o) => o.get("muid").filter(|m| py::truthy(m)),
        Value::String(s) if !s.is_empty() => Some(item),
        _ => None,
    }
}

/// The μIDs of active users among `asked`, by their folded spelling.
async fn spellings(pool: &MySqlPool, asked: &[String]) -> sqlx::Result<HashMap<String, String>> {
    let found = super::active_by_muid(pool, asked).await?;
    Ok(found.into_iter().map(|(_, m)| (fold(&m), m)).collect())
}

/// Checks every people list and rewrites its μIDs as stored. Returns the
/// rewritten lists by key.
async fn people(pool: &MySqlPool, body: &Body) -> Result<HashMap<&'static str, Vec<Value>>, Bad> {
    let mut out = HashMap::new();
    for key in PEOPLE {
        let Some(mut items) = body.get(key).and_then(people_items) else { continue };
        if let Some(text) = too_long(key, &items) {
            return Err(Bad::Text(text));
        }
        let asked: Vec<String> = items.iter().filter_map(named).filter_map(Value::as_str).map(str::to_owned).collect();
        let known = spellings(pool, &asked).await?;
        let mut invalid = Vec::new();
        for item in &mut items {
            let Some(muid) = named(item).cloned() else { continue };
            match muid.as_str().and_then(|m| known.get(&fold(m))) {
                Some(stored) if item.is_object() => item["muid"] = Value::String(stored.clone()),
                Some(stored) => *item = Value::String(stored.clone()),
                None => invalid.push(muid),
            }
        }
        if !invalid.is_empty() {
            return Err(Bad::Text(format!("Invalid MUIDs in '{key}': {}", py::repr(&Value::Array(invalid)))));
        }
        out.insert(key, items);
    }
    Ok(out)
}

/// The distinct μIDs of a checked list, in order.
fn muids(items: &[Value]) -> Vec<String> {
    let mut seen = HashSet::new();
    items.iter().filter_map(named).filter_map(Value::as_str).filter(|m| seen.insert(*m)).map(str::to_owned).collect()
}

/// Why `value` is not one of `choices`, DRF's text.
fn choice(value: &str, choices: &[&str]) -> Result<(), String> {
    if choices.contains(&value) { Ok(()) } else { Err(format!("\"{value}\" is not a valid choice.")) }
}

/// A unique column taken by another group: DRF's `UniqueValidator` text.
async fn taken(pool: &MySqlPool, column: &str, value: &str, own: Option<&str>) -> sqlx::Result<Option<String>> {
    let sql = format!("SELECT COUNT(*) FROM interest_group WHERE {column} = ? AND id <> ?");
    let n: i64 =
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(value).bind(own.unwrap_or("")).fetch_one(pool).await?;
    Ok((n > 0).then(|| format!("interest group with this {column} already exists.")))
}

/// Reads and checks the body of a create (`current` empty) or an edit.
///
/// # Errors
/// [`Bad`] in Django's order of checks.
pub async fn parse(pool: &MySqlPool, body: &Body, form: Form, current: Option<&Current>) -> Result<Draft, Bad> {
    let mut people = people(pool, body).await?;
    let mut draft = Draft::default();
    for (key, purpose) in IMAGES {
        if let Some(value) = body.get(key) {
            parse_media_ids(value, &purpose).map_err(|e| Bad::Text(format!("{key}: {e}")))?;
            draft.images.push((purpose, value.clone()));
        }
    }
    if let Some(unknown) = body.unknown_fields(&form.keys()) {
        return Err(Bad::Fields(unknown));
    }
    let create = current.is_none();
    let own = current.map(|c| c.id.as_str());
    let mut e = Errors::default();
    for (column, max) in [("name", 75), ("code", 10)] {
        match body.get(column) {
            None if create => e.add(column, REQUIRED),
            None => {}
            Some(v) => match char_field(v, &CharSpec::text(max)) {
                Ok(Some(value)) => match taken(pool, column, &value, own).await? {
                    Some(text) => e.add(column, text),
                    None if column == "name" => draft.name = Some(value),
                    None => draft.code = Some(value),
                },
                Ok(None) => {}
                Err(text) => e.add(column, text),
            },
        }
    }
    match body.get("category") {
        None if create && form == Form::Request => e.add("category", REQUIRED),
        None => {}
        Some(v) => match char_field(v, &CharSpec::text(20)).map(Option::unwrap_or_default) {
            Ok(c) => match choice(&c, &CATEGORIES) {
                Ok(()) => draft.category = Some(c),
                Err(text) => e.add("category", text),
            },
            Err(text) => e.add("category", text),
        },
    }
    if let Some(v) = body.get("status").filter(|_| form == Form::Manage) {
        let checked = char_field(v, &CharSpec::text(20)).and_then(|s| {
            let s = s.unwrap_or_default();
            choice(&s, &STATUSES).map(|()| s)
        });
        match (checked, current) {
            (Err(text), _) => e.add("status", text),
            (Ok(s), Some(c)) if s != c.status => e.add("status", STATUS_FIXED),
            (Ok(_), Some(_)) => {}
            (Ok(s), None) => draft.status = Some(s),
        }
    }
    if body.get("leads").is_some() {
        draft.leads = Some(people.get("leads").map(|items| muids(items)).unwrap_or_default());
    }
    if body.get("mentors").is_some() {
        draft.mentors = Some(people.get("mentors").map(|items| muids(items)).unwrap_or_default());
    }
    for (column, json) in TEXTS {
        let Some(sent) = body.get(column) else { continue };
        // A people list is stored as checked, with the μIDs as the user
        // table spells them, even when it came as JSON text (W2-IGA-17).
        let value = match (people.remove(column), sent) {
            (Some(items), _) => Value::String(py::dumps(&Value::Array(items))),
            (None, Value::String(_)) => sent.clone(),
            (None, other) if json => Value::String(py::dumps(other)),
            (None, other) => other.clone(),
        };
        let spec = CharSpec {
            max_length: (column == "office_hours").then_some(200),
            allow_null: true,
            allow_blank: true,
            trim: true,
        };
        match char_field(&value, &spec) {
            Ok(text) => draft.texts.push((column, text)),
            Err(text) => e.add(column, text),
        }
    }
    if !e.is_empty() {
        return Err(Bad::Fields(e));
    }
    Ok(draft)
}

#[cfg(test)]
#[path = "fields_tests.rs"]
mod tests;
