//! The staff task form (`TaskModifySerializer`, dash_task_serializer.py):
//! field rules in Django's order, errors as `message = serializer.errors`.
//!
//! - A create needs `hashtag`, `title` and `type`; an edit is partial.
//! - `created_by` and `updated_by` are never read from the body (W2-TSK-13:
//!   Django's edit let the body change the author).
//! - The shared [`crate::rules`] apply: hashtags unique and system hashtags
//!   kept (W2-TSK-4, W2-TSK-6), bounds (W2-TSK-14), `http(s)` links
//!   (W2-TSK-26).
//! - A form body reads as DRF reads HTML input: an empty value is null
//!   where null is allowed, a missing boolean is false on a create.
//! - Legacy `event` text that is the id of an existing event moves to
//!   `event_id`, as Django's `validate` does.

use chrono::NaiveDateTime;
use platform::form::{
    Body, CharSpec, Errors, INVALID_URL, NULL, REQUIRED, boolean_field, char_field, datetime_field, integer_field,
    primary_key_field, uuid_field,
};
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::row::TaskRow;
use crate::rules::{self, BONUS_MIN, INT_MAX, KARMA_MIN, USAGE_MIN};

/// A column value to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Val {
    /// Text or null.
    Text(Option<String>),
    /// An integer or null.
    Int(Option<i64>),
    /// A boolean.
    Bool(bool),
    /// A naive UTC datetime or null.
    Time(Option<NaiveDateTime>),
}

/// A validated body: the columns to write, in field order.
#[derive(Debug, Default)]
pub struct Changes {
    /// `(column, value)` pairs.
    pub set: Vec<(&'static str, Val)>,
}

impl Changes {
    /// The value given for `column`.
    pub fn get(&self, column: &str) -> Option<&Val> {
        self.set.iter().find(|(c, _)| *c == column).map(|(_, v)| v)
    }

    fn put(&mut self, column: &'static str, value: Val) {
        self.set.retain(|(c, _)| *c != column);
        self.set.push((column, value));
    }

    /// The `event_id` given, if any (`Some(None)` clears it).
    pub fn event_id(&self) -> Option<Option<&str>> {
        match self.get("event_id") {
            Some(Val::Text(v)) => Some(v.as_deref()),
            _ => None,
        }
    }
}

/// What DRF's `get_value` makes of a field.
enum Input<'a> {
    /// Not given: the field is skipped.
    Skip,
    /// Null.
    Null,
    /// A value to validate.
    Given(&'a Value),
}

const FALSE: Value = Value::Bool(false);
const EMPTY: &Value = &Value::String(String::new());

/// DRF's `Field.get_value` with its HTML-input rules.
fn input<'a>(body: &'a Body, key: &str, spec: (bool, bool), create: bool, boolean: bool) -> Input<'a> {
    let (allow_null, allow_blank) = spec;
    match body.get(key) {
        None if body.is_form() && create && boolean => Input::Given(&FALSE),
        None => Input::Skip,
        Some(Value::Null) => Input::Null,
        Some(v) if body.is_form() && v.as_str() == Some("") => match (allow_null, allow_blank) {
            (_, true) => Input::Given(EMPTY),
            (true, false) => Input::Null,
            (false, false) => Input::Skip,
        },
        Some(v) => Input::Given(v),
    }
}

const HASHTAG: CharSpec = CharSpec::text(75);
const LINK: CharSpec = CharSpec::optional(200);
const TITLE: CharSpec = CharSpec::text(75);
const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
const EVENT: CharSpec = CharSpec { max_length: Some(50), allow_null: true, allow_blank: false, trim: true };
const EVENT_ID: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: false, trim: true };

/// Validates `body`; `editing` is the task an edit changes.
pub async fn validate(
    conn: &mut MySqlConnection,
    body: &Body,
    editing: Option<&TaskRow>,
) -> sqlx::Result<Result<Changes, Errors>> {
    if let Some(errors) = body.shape_errors() {
        return Ok(Err(errors));
    }
    let create = editing.is_none();
    let mut out = Changes::default();
    let mut errors = Errors::default();

    if let Some(hashtag) = text(body, "hashtag", &HASHTAG, create, &mut errors) {
        let hashtag = hashtag.unwrap_or_default();
        match editing {
            Some(task) if rules::is_protected(&task.hashtag) && hashtag != task.hashtag => {
                errors.add("hashtag", rules::SYSTEM_HASHTAG);
            }
            _ => match rules::hashtag_clash(conn, &hashtag, editing.map(|t| t.id.as_str())).await? {
                Some(message) => errors.add("hashtag", message),
                None => out.put("hashtag", Val::Text(Some(hashtag))),
            },
        }
    }
    if let Some(link) = text(body, "discord_link", &LINK, false, &mut errors) {
        if link.as_deref().is_some_and(|l| !rules::link_ok(l)) {
            errors.add("discord_link", INVALID_URL);
        } else {
            out.put("discord_link", Val::Text(link));
        }
    }
    if let Some(title) = text(body, "title", &TITLE, create, &mut errors) {
        out.put("title", Val::Text(title));
    }
    if let Some(description) = text(body, "description", &DESCRIPTION, false, &mut errors) {
        out.put("description", Val::Text(description));
    }
    int(body, "karma", "karma", (true, KARMA_MIN), create, &mut out, &mut errors);
    key(conn, body, "channel", "channel_id", false, create, &mut out, &mut errors).await?;
    key(conn, body, "type", "type_id", true, create, &mut out, &mut errors).await?;
    boolean(body, "active", create, &mut out, &mut errors);
    boolean(body, "variable_karma", create, &mut out, &mut errors);
    int(body, "usage_count", "usage_count", (false, USAGE_MIN), create, &mut out, &mut errors);
    key(conn, body, "level", "level_id", false, create, &mut out, &mut errors).await?;
    key(conn, body, "org", "org_id", false, create, &mut out, &mut errors).await?;
    key(conn, body, "ig", "ig_id", false, create, &mut out, &mut errors).await?;
    if let Some(event) = text(body, "event", &EVENT, false, &mut errors) {
        out.put("event", Val::Text(event));
    }
    int(body, "bonus_karma", "bonus_karma", (true, BONUS_MIN), create, &mut out, &mut errors);
    match input(body, "bonus_time", (true, false), create, false) {
        Input::Skip => {}
        Input::Null => out.put("bonus_time", Val::Time(None)),
        Input::Given(v) => match datetime_field(v) {
            Ok(t) => out.put("bonus_time", Val::Time(Some(t))),
            Err(message) => errors.add("bonus_time", message),
        },
    }
    if let Some(event_id) = text(body, "event_id", &EVENT_ID, false, &mut errors) {
        if event_id.as_deref().is_some_and(|id| uuid_field(&Value::from(id)).is_err()) {
            errors.add("event_id", "Invalid event id.");
        } else {
            out.put("event_id", Val::Text(event_id));
        }
    }
    if !errors.is_empty() {
        return Ok(Err(errors));
    }
    move_event_text(conn, &mut out).await?;
    Ok(Ok(out))
}

/// Django's `validate`: event text that names an existing event, given
/// without an `event_id`, becomes the `event_id`.
async fn move_event_text(conn: &mut MySqlConnection, out: &mut Changes) -> sqlx::Result<()> {
    let Some(Val::Text(Some(text))) = out.get("event").cloned() else { return Ok(()) };
    if out.event_id().flatten().is_some_and(|id| !id.is_empty()) || uuid_field(&Value::from(text.as_str())).is_err() {
        return Ok(());
    }
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM events WHERE id = ?").bind(&text).fetch_optional(&mut *conn).await?;
    if found.is_some() {
        out.put("event", Val::Text(None));
        out.put("event_id", Val::Text(Some(text)));
    }
    Ok(())
}

/// A `CharField`: `None` when skipped, `Some(value)` when given (null is
/// `Some(None)`: DRF's skipped and null differ on an edit).
#[allow(clippy::option_option)]
fn text(body: &Body, key: &str, spec: &CharSpec, required: bool, errors: &mut Errors) -> Option<Option<String>> {
    match input(body, key, (spec.allow_null, spec.allow_blank), false, false) {
        Input::Skip if required => {
            errors.add(key, REQUIRED);
            None
        }
        Input::Skip => None,
        Input::Null if spec.allow_null => Some(None),
        Input::Null => {
            errors.add(key, NULL);
            None
        }
        Input::Given(v) => match char_field(v, spec) {
            Ok(value) => Some(value),
            Err(message) => {
                errors.add(key, message);
                None
            }
        },
    }
}

/// An `IntegerField`: `(allow_null, min)`.
fn int(
    body: &Body,
    key: &str,
    column: &'static str,
    (allow_null, min): (bool, i64),
    create: bool,
    out: &mut Changes,
    errors: &mut Errors,
) {
    match input(body, key, (allow_null, false), create, false) {
        Input::Skip => {}
        Input::Null if allow_null => out.put(column, Val::Int(None)),
        Input::Null => errors.add(key, NULL),
        Input::Given(v) => match integer_field(v, Some(min), Some(INT_MAX)) {
            Ok(n) => out.put(column, Val::Int(Some(n))),
            Err(message) => errors.add(key, message),
        },
    }
}

/// A `BooleanField` (not null).
fn boolean(body: &Body, key: &'static str, create: bool, out: &mut Changes, errors: &mut Errors) {
    match input(body, key, (false, false), create, true) {
        Input::Skip => {}
        Input::Null => errors.add(key, NULL),
        Input::Given(v) => match boolean_field(v, false) {
            Ok(b) => out.put(key, Val::Bool(b.unwrap_or(false))),
            Err(message) => errors.add(key, message),
        },
    }
}

/// A `PrimaryKeyRelatedField` on the table named like `key`.
#[allow(clippy::too_many_arguments)]
async fn key(
    conn: &mut MySqlConnection,
    body: &Body,
    key: &str,
    column: &'static str,
    required: bool,
    create: bool,
    out: &mut Changes,
    errors: &mut Errors,
) -> sqlx::Result<()> {
    let table = match key {
        "channel" => "channel",
        "type" => "task_type",
        "level" => "level",
        "org" => "organization",
        _ => "interest_group",
    };
    match input(body, key, (!required, false), false, false) {
        Input::Skip if required && create => errors.add(key, REQUIRED),
        Input::Skip => {}
        Input::Null if required => errors.add(key, NULL),
        Input::Null => out.put(column, Val::Text(None)),
        Input::Given(v) => match primary_key_field(&mut *conn, table, v, !required).await? {
            Ok(id) => out.put(column, Val::Text(id)),
            Err(message) => errors.add(key, message),
        },
    }
    Ok(())
}

/// A query with one more bound value.
type Query<'q> = sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>;

/// Binds `value` to the next `?` of `q`.
pub fn bind<'q>(q: Query<'q>, value: &'q Val) -> Query<'q> {
    match value {
        Val::Text(v) => q.bind(v.as_deref()),
        Val::Int(v) => q.bind(*v),
        Val::Bool(v) => q.bind(*v),
        Val::Time(v) => q.bind(*v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue, header};

    fn form(text: &str) -> Body {
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/x-www-form-urlencoded"));
        Body::parse(&h, text.as_bytes()).unwrap_or_default()
    }

    fn json(v: &Value) -> Body {
        Body::from_json(v.as_object().cloned().unwrap_or_default())
    }

    fn kind(i: &Input<'_>) -> String {
        match i {
            Input::Skip => "skip".into(),
            Input::Null => "null".into(),
            Input::Given(v) => v.to_string(),
        }
    }

    #[test]
    fn form_input_reads_as_drf_reads_html() {
        let body = form("a=&b=x");
        assert_eq!(kind(&input(&body, "a", (true, false), false, false)), "null");
        assert_eq!(kind(&input(&body, "a", (true, true), false, false)), "\"\"");
        assert_eq!(kind(&input(&body, "a", (false, false), false, false)), "skip");
        assert_eq!(kind(&input(&body, "b", (false, false), false, false)), "\"x\"");
        assert_eq!(kind(&input(&body, "missing", (false, false), true, true)), "false");
        assert_eq!(kind(&input(&body, "missing", (false, false), false, true)), "skip");
        assert_eq!(kind(&input(&body, "missing", (false, false), true, false)), "skip");
    }

    #[test]
    fn json_input_keeps_empty_text_and_null() {
        let body = json(&serde_json::json!({"a": "", "n": null}));
        assert_eq!(kind(&input(&body, "a", (true, false), false, false)), "\"\"");
        assert_eq!(kind(&input(&body, "n", (false, false), false, false)), "null");
        assert_eq!(kind(&input(&body, "missing", (false, false), true, true)), "skip");
    }

    #[test]
    fn changes_hold_one_value_per_column() {
        let mut c = Changes::default();
        c.put("event", Val::Text(Some("x".into())));
        c.put("event", Val::Text(None));
        assert_eq!(c.set.len(), 1);
        assert_eq!(c.get("event"), Some(&Val::Text(None)));
        assert_eq!(c.event_id(), None);
        c.put("event_id", Val::Text(Some("e".into())));
        assert_eq!(c.event_id(), Some(Some("e")));
    }

    #[test]
    fn text_fields_report_required_null_and_length() {
        let mut errors = Errors::default();
        let body = json(&serde_json::json!({"t": null, "long": "x".repeat(76)}));
        assert_eq!(text(&body, "missing", &TITLE, true, &mut errors), None);
        assert_eq!(text(&body, "t", &TITLE, false, &mut errors), None);
        assert_eq!(text(&body, "t", &DESCRIPTION, false, &mut errors), Some(None));
        assert_eq!(text(&body, "long", &TITLE, false, &mut errors), None);
        assert_eq!(
            Value::Object(errors.0),
            serde_json::json!({
                "missing": [REQUIRED],
                "t": [NULL],
                "long": ["Ensure this field has no more than 75 characters."],
            })
        );
    }

    #[test]
    fn numbers_and_booleans_keep_their_bounds() {
        let body = json(&serde_json::json!({"k": 0, "n": null, "u": null, "b": "yes", "bad": "maybe"}));
        let (mut out, mut errors) = (Changes::default(), Errors::default());
        int(&body, "k", "karma", (true, KARMA_MIN), true, &mut out, &mut errors);
        int(&body, "n", "karma2", (true, KARMA_MIN), true, &mut out, &mut errors);
        int(&body, "u", "usage_count", (false, USAGE_MIN), true, &mut out, &mut errors);
        boolean(&body, "b", true, &mut out, &mut errors);
        boolean(&body, "bad", true, &mut out, &mut errors);
        assert_eq!(out.get("karma2"), Some(&Val::Int(None)));
        assert_eq!(out.get("b"), Some(&Val::Bool(true)));
        assert_eq!(
            Value::Object(errors.0),
            serde_json::json!({
                "k": ["Ensure this value is greater than or equal to 1."],
                "u": [NULL],
                "bad": ["Must be a valid boolean."],
            })
        );
    }
}
