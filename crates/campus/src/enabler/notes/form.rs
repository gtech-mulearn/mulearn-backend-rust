//! The bodies of the note writes: Django's `EnablerCampusNoteSerializer` (POST) and
//! `EnablerCampusNoteUpdateSerializer` (PATCH), strict like every serializer of the project (a key outside
//! the serializer's fields is `{key: ["Unknown field."]}`), with DRF's field messages.
//!
//! - `note`: required on POST, never null or blank, trimmed; at most [`NOTE_BYTES`] bytes, what the column
//!   holds (Django let MySQL refuse a longer text with a 500: W3-ENH-7).
//! - `status` is one of [`STATUSES`], `priority` one of [`PRIORITIES`], matched without regard to ASCII case
//!   and stored lowercase (owner default E-Q5; Django stored any text of 20 characters: W3-ENH-6). POST
//!   defaults them to `open` and `medium`, as the columns do.
//! - `follow_up_date`: `YYYY-MM-DD` or null, never before today's UTC date.
//! - PATCH reads the note's id from `note_id` and checks the other keys without it (Django refused `note_id`
//!   itself, so no edit ever passed: W3-ENH-1). POST accepts the serializer's read-only keys and ignores
//!   them, as DRF does.

use chrono::NaiveDate;
use platform::form::{Body, CharSpec, Errors, NULL, date_field};
use platform::py;
use platform::sql::Arg;
use serde_json::Value;

/// The keys a POST body may hold: the serializer's fields, the read-only ones included.
pub const CREATE_KEYS: [&str; 8] =
    ["id", "enabler_name", "note", "status", "priority", "follow_up_date", "created_at", "updated_at"];
/// The keys a PATCH body may hold besides [`NOTE_ID`].
pub const UPDATE_KEYS: [&str; 4] = ["note", "status", "priority", "follow_up_date"];
/// The key naming the note a PATCH or DELETE acts on.
pub const NOTE_ID: &str = "note_id";
/// Django's 400 without a [`NOTE_ID`].
pub const NO_NOTE_ID: &str = "note_id is required";
/// The statuses a note may have.
pub const STATUSES: [&str; 2] = ["open", "closed"];
/// The priorities a note may have.
pub const PRIORITIES: [&str; 3] = ["low", "medium", "high"];
/// A new note's status when the body has none.
pub const DEFAULT_STATUS: &str = "open";
/// A new note's priority when the body has none.
pub const DEFAULT_PRIORITY: &str = "medium";
/// The longest note text, in UTF-8 bytes: a MySQL `TEXT` column's size.
pub const NOTE_BYTES: usize = 65_535;
/// The serializer's message for a follow-up day before today.
pub const PAST: &str = "Follow-up date cannot be in the past.";

/// `note`: a DRF `CharField` without a length limit (the byte limit is checked after).
const NOTE: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// A checked body; `None` where it did not send the field.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Draft {
    /// The text, trimmed.
    pub note: Option<String>,
    /// The status, lowercase.
    pub status: Option<&'static str>,
    /// The priority, lowercase.
    pub priority: Option<&'static str>,
    /// The follow-up day; `Some(None)` clears it.
    pub follow_up_date: Option<Option<NaiveDate>>,
}

/// Takes [`NOTE_ID`] out of `body`; `None` when it is missing or falsy in Python (`if not note_id`). A value
/// that is not text names no note (its Python `str`).
///
/// ```
/// use campus::enabler::notes::form::note_id;
/// use platform::form::Body;
/// use serde_json::json;
/// let mut body = Body::from_json(json!({"note_id": "n-1", "note": "x"}).as_object().unwrap().clone());
/// assert_eq!(note_id(&mut body).as_deref(), Some("n-1"));
/// assert_eq!(body.keys().collect::<Vec<_>>(), ["note"]);
/// for falsy in [json!(""), json!(0), json!(null)] {
///     assert_eq!(note_id(&mut Body::from_json(json!({"note_id": falsy}).as_object().unwrap().clone())), None);
/// }
/// assert_eq!(note_id(&mut Body::from_json(json!({"note_id": 7}).as_object().unwrap().clone())).as_deref(), Some("7"));
/// ```
pub fn note_id(body: &mut Body) -> Option<String> {
    body.remove(NOTE_ID).filter(py::truthy).map(|v| py::to_str(&v))
}

/// One of `choices`, matched without regard to ASCII case; DRF's `ChoiceField` messages otherwise.
///
/// ```
/// use campus::enabler::notes::form::{STATUSES, choice};
/// use serde_json::json;
/// assert_eq!(choice(&json!("Closed"), &STATUSES), Ok("closed"));
/// assert_eq!(choice(&json!("done"), &STATUSES), Err("\"done\" is not a valid choice.".into()));
/// assert_eq!(choice(&json!(true), &STATUSES), Err("\"True\" is not a valid choice.".into()));
/// assert_eq!(choice(&json!(null), &STATUSES), Err("This field may not be null.".into()));
/// ```
///
/// # Errors
/// The message for a null or a value outside `choices`.
pub fn choice(value: &Value, choices: &[&'static str]) -> Result<&'static str, String> {
    let found = value.as_str().and_then(|text| choices.iter().find(|c| c.eq_ignore_ascii_case(text)));
    match (found, value) {
        (Some(c), _) => Ok(c),
        (None, Value::Null) => Err(NULL.to_owned()),
        (None, other) => Err(format!("\"{}\" is not a valid choice.", py::to_str(other))),
    }
}

/// The checked `note` text.
///
/// ```
/// use campus::enabler::notes::form::{NOTE_BYTES, note_text};
/// use serde_json::json;
/// assert_eq!(note_text(&json!("  Visit  ")), Ok("Visit".into()));
/// assert_eq!(note_text(&json!("é".repeat(NOTE_BYTES / 2))).map(|t| t.len()), Ok(NOTE_BYTES - 1));
/// assert_eq!(note_text(&json!("x".repeat(NOTE_BYTES + 1))), Err("Ensure this field has no more than 65535 bytes.".into()));
/// assert_eq!(note_text(&json!(" ")), Err("This field may not be blank.".into()));
/// ```
///
/// # Errors
/// DRF's `CharField` message, or the length limit's.
pub fn note_text(value: &Value) -> Result<String, String> {
    let text = platform::form::char_field(value, &NOTE)?.unwrap_or_default();
    if text.len() > NOTE_BYTES {
        return Err(format!("Ensure this field has no more than {NOTE_BYTES} bytes."));
    }
    Ok(text)
}

/// The checked `follow_up_date`: null clears it; a day before `today` is [`PAST`]. In a form body an empty
/// value is null, as DRF reads HTML input.
///
/// ```
/// use campus::enabler::notes::form::{PAST, follow_up};
/// use serde_json::json;
/// let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
/// assert_eq!(follow_up(&json!("2026-12-25"), false, today), Ok(Some(today)));
/// assert_eq!(follow_up(&json!("2026-12-24"), false, today), Err(PAST.into()));
/// assert_eq!(follow_up(&json!(null), false, today), Ok(None));
/// assert_eq!(follow_up(&json!(""), true, today), Ok(None));
/// assert!(follow_up(&json!(""), false, today).unwrap_err().starts_with("Date has wrong format."));
/// ```
///
/// # Errors
/// DRF's `DateField` message, or [`PAST`].
pub fn follow_up(value: &Value, form: bool, today: NaiveDate) -> Result<Option<NaiveDate>, String> {
    let value = if form && value.as_str() == Some("") { &Value::Null } else { value };
    match date_field(value)? {
        Some(day) if day < today => Err(PAST.to_owned()),
        day => Ok(day),
    }
}

/// Checks `body` against `keys` (POST: [`CREATE_KEYS`], PATCH: [`UPDATE_KEYS`]); `create` makes `note`
/// required. Unknown keys are refused before any field is read; field errors come in the serializer's
/// field order.
///
/// # Errors
/// The unknown keys, or every field's errors.
pub fn draft(body: &Body, keys: &[&str], create: bool, today: NaiveDate) -> Result<Draft, Errors> {
    if let Some(unknown) = body.unknown_fields(keys) {
        return Err(unknown);
    }
    let mut e = Errors::default();
    let mut d = Draft::default();
    match body.get("note") {
        Some(v) => match note_text(v) {
            Ok(text) => d.note = Some(text),
            Err(m) => e.add("note", m),
        },
        None if create => e.add("note", platform::form::REQUIRED),
        None => {}
    }
    for (key, choices) in [("status", &STATUSES[..]), ("priority", &PRIORITIES[..])] {
        let Some(v) = body.get(key) else { continue };
        match choice(v, choices) {
            Ok(c) if key == "status" => d.status = Some(c),
            Ok(c) => d.priority = Some(c),
            Err(m) => e.add(key, m),
        }
    }
    if let Some(v) = body.get("follow_up_date") {
        match follow_up(v, body.is_form(), today) {
            Ok(day) => d.follow_up_date = Some(day),
            Err(m) => e.add("follow_up_date", m),
        }
    }
    if e.is_empty() { Ok(d) } else { Err(e) }
}

impl Draft {
    /// The `SET` list of an edit by `editor` and its values: the fields sent, then the editor and the time.
    ///
    /// ```
    /// use campus::enabler::notes::form::Draft;
    /// use platform::sql::Arg;
    /// let d = Draft { status: Some("closed"), follow_up_date: Some(None), ..Draft::default() };
    /// let (sql, args) = d.sets("me");
    /// assert_eq!(sql, "status = ?, follow_up_date = ?, updated_by = ?, updated_at = UTC_TIMESTAMP()");
    /// assert_eq!(args, [Arg::Str("closed".into()), Arg::MaybeStr(None), Arg::Str("me".into())]);
    /// ```
    pub fn sets(&self, editor: &str) -> (String, Vec<Arg>) {
        let mut cols = Vec::new();
        let mut args = Vec::new();
        if let Some(note) = &self.note {
            cols.push("note = ?");
            args.push(Arg::Str(note.clone()));
        }
        for (col, value) in [("status = ?", self.status), ("priority = ?", self.priority)] {
            if let Some(value) = value {
                cols.push(col);
                args.push(Arg::Str(value.to_owned()));
            }
        }
        if let Some(day) = self.follow_up_date {
            cols.push("follow_up_date = ?");
            args.push(Arg::MaybeStr(day.map(|d| d.format("%Y-%m-%d").to_string())));
        }
        cols.extend(["updated_by = ?", "updated_at = UTC_TIMESTAMP()"]);
        args.push(Arg::Str(editor.to_owned()));
        (cols.join(", "), args)
    }
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
