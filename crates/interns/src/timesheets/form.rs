//! The timesheet bodies (Django `timesheet/serializers.py`
//! `TaskUpdateEntrySerializer`, `InternTimesheetSerializer`,
//! `InternTimesheetEditSerializer`): field rules only; the rules that read
//! the date or the database are the handlers'.

use chrono::NaiveDate;
use platform::form::{Body, CharSpec, Errors, NULL, REQUIRED, char_field, date_field};
use serde_json::{Map, Value, json};

use crate::form::{Decimal, choice, decimal, many, required_text};
use crate::model::INTERN_EDITABLE;

/// The body keys both serializers accept, in Django's field order.
pub const FIELDS: [&str; 7] =
    ["entry_date", "task", "description", "hours", "blockers", "end_of_day_note", "edit_reason"];
/// The keys of one task entry.
const ENTRY_FIELDS: [&str; 3] = ["task_id", "status", "remark"];
/// The description's length limits.
const DESCRIPTION: CharSpec = CharSpec { max_length: Some(2000), allow_null: false, allow_blank: false, trim: true };
/// `DESCRIPTION_ERRORS['min_length']`.
pub const DESCRIPTION_SHORT: &str = "Description must be at least 30 characters.";
/// `blockers` and `end_of_day_note`.
const NOTE: CharSpec = CharSpec::optional(1000);
/// `edit_reason` on submit (accepted, then dropped).
const REASON: CharSpec = CharSpec::optional(300);
/// `edit_reason` on edit: required, never blank or null.
const EDIT_REASON: CharSpec = CharSpec::text(300);

/// One `task` entry: a task's new status and the intern's remark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// `intern_task.id`.
    pub task_id: String,
    /// One of [`INTERN_EDITABLE`] (W4-INT-13).
    pub status: String,
    /// The remark, if any.
    pub remark: Option<String>,
}

/// The fields a body sent, valid. A field the body left out is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fields {
    /// `entry_date`.
    pub entry_date: Option<NaiveDate>,
    /// `task`: `Some(None)` for an explicit null.
    pub task: Option<Option<Vec<Entry>>>,
    /// `description`.
    pub description: Option<String>,
    /// `hours`.
    pub hours: Option<Decimal>,
    /// `blockers`: `Some(None)` for null.
    pub blockers: Option<Option<String>>,
    /// `end_of_day_note`: `Some(None)` for null.
    pub end_of_day_note: Option<Option<String>>,
    /// `edit_reason`.
    pub edit_reason: Option<Option<String>>,
}

/// One `TaskUpdateEntrySerializer` object.
fn entry(map: &Map<String, Value>) -> Result<Entry, Map<String, Value>> {
    let mut e = Errors::default();
    let task_id = required_text(map, "task_id").map_err(|m| e.add("task_id", m)).ok();
    let status = match map.get("status") {
        None => Err(REQUIRED.to_owned()),
        Some(v) => choice(v, &INTERN_EDITABLE),
    }
    .map_err(|m| e.add("status", m))
    .ok();
    let remark = match map.get("remark") {
        None => Ok(None),
        Some(v) => char_field(v, &CharSpec { max_length: None, ..CharSpec::optional(0) }),
    }
    .map_err(|m| e.add("remark", m))
    .ok()
    .flatten();
    match (task_id, status) {
        (Some(task_id), Some(status)) if e.is_empty() => Ok(Entry { task_id, status, remark }),
        _ => Err(e.0),
    }
}

/// The fields of `body`, valid, in Django's order. `partial` is the edit
/// serializer: nothing is required and `edit_reason` may not be blank.
///
/// # Errors
/// The unknown keys, else every field's errors (`serializer.errors`).
pub fn read(body: &Body, partial: bool) -> Result<Fields, Errors> {
    if let Some(e) = body.unknown_fields(&FIELDS) {
        return Err(e);
    }
    let mut e = Errors::default();
    let mut f = Fields::default();
    match body.get("entry_date") {
        None if !partial => e.add("entry_date", REQUIRED),
        None => {}
        Some(Value::Null) => e.add("entry_date", NULL),
        Some(v) => match date_field(v) {
            Ok(d) => f.entry_date = d,
            Err(m) => e.add("entry_date", m),
        },
    }
    if let Some(v) = body.get("task") {
        match many(v, &ENTRY_FIELDS, entry) {
            Ok(items) => f.task = Some(items),
            Err(errors) => e.set("task", errors),
        }
    }
    match body.char("description", &DESCRIPTION, !partial) {
        Ok(Some(d)) if d.chars().count() < 30 => e.add("description", DESCRIPTION_SHORT),
        Ok(d) => f.description = d,
        Err(m) => e.add("description", m),
    }
    match body.get("hours") {
        None if !partial => e.add("hours", REQUIRED),
        None => {}
        Some(Value::Null) => e.add("hours", NULL),
        Some(v) => match decimal(v, 4) {
            Ok(h) => f.hours = Some(h),
            Err(m) => e.add("hours", m),
        },
    }
    for (key, slot) in [("blockers", &mut f.blockers), ("end_of_day_note", &mut f.end_of_day_note)] {
        if body.get(key).is_some() {
            match body.char(key, &NOTE, false) {
                Ok(v) => *slot = Some(v),
                Err(m) => e.add(key, m),
            }
        }
    }
    if body.get("edit_reason").is_some() {
        match body.char("edit_reason", if partial { &EDIT_REASON } else { &REASON }, false) {
            Ok(v) => f.edit_reason = Some(v),
            Err(m) => e.add("edit_reason", m),
        }
    }
    if e.is_empty() { Ok(f) } else { Err(e) }
}

/// A `validate()` error: `{field: [text]}`.
///
/// ```
/// let e = interns::timesheets::form::field_error("hours", "No.");
/// assert_eq!(serde_json::Value::Object(e.0), serde_json::json!({"hours": ["No."]}));
/// ```
pub fn field_error(field: &str, text: impl Into<String>) -> Errors {
    let mut e = Errors::default();
    e.add(field, text);
    e
}

/// `validate()`'s hours rule: more than 0, at most 24.
///
/// # Errors
/// Django's message under `hours`.
pub fn check_hours(hours: &Decimal) -> Result<(), Errors> {
    if hours.hundredths <= 0 {
        return Err(field_error("hours", "Hours must be greater than 0."));
    }
    if hours.hundredths > 2400 {
        return Err(field_error("hours", "Hours cannot exceed 24 in a single day."));
    }
    Ok(())
}

/// The stored snapshot of the entries: `{task_id, title, status, remark}`
/// each, the remark `""` when none. `titles` holds each task's title.
///
/// ```
/// use interns::timesheets::form::{Entry, snapshot};
/// let e = Entry { task_id: "t".into(), status: "IN_PROGRESS".into(), remark: None };
/// assert_eq!(snapshot(&[e], |_| "Login".into()),
///     serde_json::json!([{"task_id": "t", "title": "Login", "status": "IN_PROGRESS", "remark": ""}]));
/// ```
pub fn snapshot(entries: &[Entry], title: impl Fn(&str) -> String) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|e| {
                json!({
                    "task_id": e.task_id,
                    "title": title(&e.task_id),
                    "status": e.status,
                    "remark": e.remark.clone().unwrap_or_default(),
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests;
