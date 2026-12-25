//! The write serializers (`OfficeHoursWriteSerializer`,
//! `_EpisodeWriteSerializer`, `GrabYourSuperpowersWriteSerializer`): one
//! reader for every show, its fields checked in declaration order.
//!
//! - Strict, as every serializer of the project: a key outside the show's
//!   fields fails with "Unknown field." alone.
//! - `partial` (PATCH) skips fields not sent; a create needs the required ones.
//! - Links are Django's `URLValidator` on `http(s)` only: DRF also took
//!   `ftp://` (W4-MED-12).
//! - Interest group ids are deduplicated, first one first (W4-MED-4): a
//!   repeated id made Django's link insert fail.

use std::collections::HashSet;
use std::hash::BuildHasher;

use chrono::{NaiveDate, NaiveTime};
use platform::form::{Body, CharSpec, Errors, INVALID_URL, NULL, REQUIRED, char_field, list_items};
use platform::py;
use serde_json::Value;
use sqlx::MySqlPool;

use crate::parse::{DMY_WRONG, TIME_WRONG, YMD_WRONG, ZONES, dmy_date, not_a_choice, time_of_day};
use crate::show::Show;

/// A field a partial body leaves out (`None`), sends as null (`Some(None)`)
/// or sends.
pub type Sent<T> = Option<Option<T>>;

/// The fields a body set, checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fields {
    /// `title` (`topic` of the episodes).
    pub title: Option<String>,
    /// `date`.
    pub date: Option<NaiveDate>,
    /// `time`.
    pub time: Option<NaiveTime>,
    /// `performer`.
    pub performer: Sent<String>,
    /// `designation`.
    pub designation: Sent<String>,
    /// `description`.
    pub description: Sent<String>,
    /// `link`.
    pub link: Sent<String>,
    /// `campus`.
    pub campus: Option<String>,
    /// `zone`.
    pub zone: Sent<String>,
    /// Office Hours' interest group ids, deduplicated; null is none.
    pub interest_groups: Option<Vec<String>>,
}

/// Every field a show's body may send.
pub const fn allowed(show: Show) -> &'static [&'static str] {
    match show {
        Show::OfficeHours => &[
            "title",
            "date",
            "time",
            "performer",
            "designation",
            "description",
            "link",
            "interest_groups",
            "poster_thumbnail",
        ],
        Show::SaltMangoTree | Show::InspirationStation => {
            &["topic", "campus", "zone", "date", "time", "description", "link"]
        }
        Show::GrabYourSuperpowers => {
            &["title", "date", "time", "description", "performer", "designation", "campus", "link"]
        }
    }
}

/// `CharField(max_length=n, required=False, allow_blank=True, allow_null=True)`.
const OPTIONAL_200: CharSpec = CharSpec::optional(200);

/// `CharField(required=False, allow_blank=True, allow_null=True)`.
const OPTIONAL_TEXT: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };

/// One `CharField`, `None` when not sent. A form's blank is null for a
/// field that takes null and not blank (DRF's HTML input rule).
fn text(body: &Body, key: &str, spec: &CharSpec) -> Result<Sent<String>, String> {
    let Some(v) = body.get(key) else { return Ok(None) };
    if body.is_form() && spec.allow_null && !spec.allow_blank && v.as_str() == Some("") {
        return Ok(Some(None));
    }
    char_field(v, spec).map(Some)
}

/// DRF's `URLField(max_length=500, allow_blank=True, allow_null=True)`:
/// every validator that fails, in DRF's order.
///
/// ```
/// use media_content::form::link;
/// use serde_json::json;
/// assert_eq!(link(&json!(" https://meet.example/x ")), Ok(Some("https://meet.example/x".into())));
/// assert_eq!(link(&json!("")), Ok(Some(String::new())));
/// assert_eq!(link(&json!(null)), Ok(None));
/// assert_eq!(link(&json!("ftp://files.example")), Err(vec!["Enter a valid URL.".into()]));
/// assert_eq!(link(&json!(format!("https://x.example/{}", "a".repeat(500)))).unwrap_err().len(), 1);
/// ```
///
/// # Errors
/// The field's messages.
pub fn link(v: &Value) -> Result<Option<String>, Vec<String>> {
    let Some(text) = char_field(v, &CharSpec { max_length: None, ..OPTIONAL_TEXT }).map_err(|e| vec![e])? else {
        return Ok(None);
    };
    if text.is_empty() {
        return Ok(Some(text));
    }
    let mut errors = Vec::new();
    if text.chars().count() > 500 {
        errors.push("Ensure this field has no more than 500 characters.".to_owned());
    }
    if !catalog::settings::url::valid(&text) {
        errors.push(INVALID_URL.to_owned());
    }
    if errors.is_empty() { Ok(Some(text)) } else { Err(errors) }
}

/// A `DateField`/`TimeField` value: null refused, text parsed by `parse`,
/// anything else `wrong`.
fn when<T>(v: &Value, parse: impl Fn(&str) -> Option<T>, wrong: &str) -> Result<T, String> {
    match v {
        Value::Null => Err(NULL.to_owned()),
        Value::String(s) => parse(s).ok_or_else(|| wrong.to_owned()),
        _ => Err(wrong.to_owned()),
    }
}

/// The episodes' `zone` (`ChoiceField(required=False, allow_null=True)`).
fn zone(body: &Body, v: &Value) -> Result<Option<String>, String> {
    if v.is_null() || (body.is_form() && v.as_str() == Some("")) {
        return Ok(None);
    }
    let shown = py::to_str(v);
    if ZONES.contains(&shown.as_str()) { Ok(Some(shown)) } else { Err(not_a_choice(&shown)) }
}

/// The ids, each once, in the order first sent.
///
/// ```
/// let ids = vec!["b".to_owned(), "a".to_owned(), "b".to_owned()];
/// assert_eq!(media_content::form::dedupe(ids), ["b", "a"]);
/// ```
pub fn dedupe(ids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|id| seen.insert(id.clone())).collect()
}

/// `interest_groups` as `_querydict_to_plain_dict` reads a form body: one
/// value starting `[` is JSON, other text one id, blank none; repeated
/// values are the list.
fn form_list(values: Vec<Value>) -> Value {
    let [only] = values.as_slice() else { return Value::Array(values) };
    let stripped = py::strip(only.as_str().unwrap_or_default());
    if stripped.starts_with('[')
        && let Ok(parsed) = serde_json::from_str::<Value>(stripped)
    {
        return parsed;
    }
    Value::Array(if stripped.is_empty() { Vec::new() } else { vec![Value::String(stripped.to_owned())] })
}

/// `ListField(child=CharField(), allow_null=True)`: the ids, or the errors.
fn id_list(raw: &Value) -> Result<Vec<String>, Value> {
    let items = match raw {
        Value::Null => return Ok(Vec::new()),
        Value::Array(items) => items,
        other => {
            let text = format!("Expected a list of items but got type \"{}\".", py::type_name(other));
            return Err(Value::Array(vec![Value::String(text)]));
        }
    };
    let child =
        |v: &Value| char_field(v, &CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true });
    list_items(items, child).map(|ids| ids.into_iter().flatten().collect())
}

/// The ids that name no interest group, compared exactly as Django's set
/// did, in the order sent; `known` ids need no query.
async fn unknown_igs<S: BuildHasher>(
    pool: &MySqlPool,
    ids: &[String],
    known: &HashSet<String, S>,
) -> sqlx::Result<Vec<String>> {
    let ask: Vec<&String> = ids.iter().filter(|id| !known.contains(*id)).collect();
    if ask.is_empty() {
        return Ok(Vec::new());
    }
    let found: HashSet<String> =
        platform::sql::query_as_in::<(String,)>("SELECT id FROM interest_group WHERE id IN ({ids})", &[], &ask)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|(id,)| id)
            .collect();
    Ok(ask.into_iter().filter(|id| !found.contains(*id)).cloned().collect())
}

/// Reads `body` as `show`'s write serializer does. `known` holds interest
/// group ids already known to exist (the import's).
///
/// # Errors
/// A database error; the field errors are the inner `Err`.
pub async fn read<S: BuildHasher>(
    pool: &MySqlPool,
    show: Show,
    body: &Body,
    partial: bool,
    known: &HashSet<String, S>,
) -> sqlx::Result<Result<Fields, Errors>> {
    if let Some(unknown) = body.unknown_fields(allowed(show)) {
        return Ok(Err(unknown));
    }
    let mut e = Errors::default();
    let mut f = Fields::default();
    let title_key = if matches!(show, Show::SaltMangoTree | Show::InspirationStation) { "topic" } else { "title" };
    for &key in allowed(show) {
        let Some(v) = body.get(key) else {
            let required =
                matches!(key, "title" | "topic" | "date" | "time") || (key == "campus" && show != Show::OfficeHours);
            if required && !partial {
                e.add(key, REQUIRED);
            }
            continue;
        };
        let result: Result<(), Value> = match key {
            _ if key == title_key => text(body, key, &CharSpec::text(300)).map(|t| f.title = t.flatten()).map_err(one),
            "campus" => text(body, key, &CharSpec::text(200)).map(|t| f.campus = t.flatten()).map_err(one),
            "date" if show == Show::OfficeHours => text(body, key, &CharSpec { max_length: None, ..CharSpec::text(0) })
                .map_err(one)
                .and_then(|t| dmy_date(&t.flatten().unwrap_or_default()).ok_or_else(|| one(DMY_WRONG.into())))
                .map(|d| f.date = Some(d)),
            "date" => when(v, platform::time::strptime_ymd, YMD_WRONG).map(|d| f.date = Some(d)).map_err(one),
            "time" => when(v, time_of_day, TIME_WRONG).map(|t| f.time = Some(t)).map_err(one),
            "performer" => text(body, key, &OPTIONAL_200).map(|t| f.performer = t).map_err(one),
            "designation" => text(body, key, &OPTIONAL_200).map(|t| f.designation = t).map_err(one),
            "description" => text(body, key, &OPTIONAL_TEXT).map(|t| f.description = t).map_err(one),
            "link" => link(v).map(|l| f.link = Some(l)).map_err(|all| all.into_iter().map(Value::String).collect()),
            "zone" => zone(body, v).map(|z| f.zone = Some(z)).map_err(one),
            "interest_groups" => {
                let raw = if body.is_form() { body.list(key).and_then(Result::ok).map(form_list) } else { None };
                match id_list(raw.as_ref().unwrap_or(v)) {
                    Ok(ids) => {
                        let ids = dedupe(ids);
                        let unknown = unknown_igs(pool, &ids, known).await?;
                        f.interest_groups = Some(ids);
                        if unknown.is_empty() {
                            Ok(())
                        } else {
                            Err(one(format!("Unknown interest group id(s): {}.", unknown.join(", "))))
                        }
                    }
                    Err(errors) => Err(errors),
                }
            }
            "poster_thumbnail" if matches!(v, Value::Bool(_) | Value::Array(_) | Value::Object(_)) => {
                Err(one("Not a valid string.".into()))
            }
            _ => Ok(()),
        };
        if let Err(errors) = result {
            e.set(key, errors);
        }
    }
    Ok(if e.is_empty() { Ok(f) } else { Err(e) })
}

/// One message as DRF lists it.
fn one(message: String) -> Value {
    Value::Array(vec![Value::String(message)])
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
