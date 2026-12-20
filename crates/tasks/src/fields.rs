//! DRF field rules shared by the task forms: how a body's value reads
//! (`Field.get_value`, with HTML input rules for form bodies), and the
//! `CharField`, `IntegerField`, `BooleanField` and `PrimaryKeyRelatedField`
//! checks that write into [`Changes`].

use platform::envelope::ApiError;
use platform::form::{
    Body, CharSpec, Errors, NULL, REQUIRED, boolean_field, char_field, integer_field, primary_key_field,
};
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::changes::{Changes, Val};
use crate::rules::INT_MAX;

/// One field error as `message = {field: [text]}`.
pub fn error(field: &str, text: &str) -> ApiError {
    let mut errors = Errors::default();
    errors.add(field, text);
    errors.into_message_error()
}

/// What DRF's `get_value` makes of a field.
pub enum Input<'a> {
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
pub fn input<'a>(body: &'a Body, key: &str, spec: (bool, bool), create: bool, boolean: bool) -> Input<'a> {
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

/// A `CharField`: `None` when skipped, `Some(value)` when given (null is
/// `Some(None)`: DRF's skipped and null differ on an edit).
#[allow(clippy::option_option)]
pub fn text(body: &Body, key: &str, spec: &CharSpec, required: bool, errors: &mut Errors) -> Option<Option<String>> {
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

/// An `IntegerField`: `(allow_null, min)`; `required` reports a missing
/// value.
pub fn int(
    body: &Body,
    key: &str,
    column: &'static str,
    (allow_null, min): (bool, i64),
    required: bool,
    out: &mut Changes,
    errors: &mut Errors,
) {
    match input(body, key, (allow_null, false), false, false) {
        Input::Skip if required => errors.add(key, REQUIRED),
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
pub fn boolean(body: &Body, key: &'static str, create: bool, out: &mut Changes, errors: &mut Errors) {
    match input(body, key, (false, false), create, true) {
        Input::Skip => {}
        Input::Null => errors.add(key, NULL),
        Input::Given(v) => match boolean_field(v, false) {
            Ok(b) => out.put(key, Val::Bool(b.unwrap_or(false))),
            Err(message) => errors.add(key, message),
        },
    }
}

/// A `PrimaryKeyRelatedField` on the table named like `key`; a required
/// key must be given when `full` (a create or a full update).
#[allow(clippy::too_many_arguments)]
pub async fn key(
    conn: &mut MySqlConnection,
    body: &Body,
    key: &str,
    column: &'static str,
    required: bool,
    full: bool,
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
        Input::Skip if required && full => errors.add(key, REQUIRED),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{KARMA_MIN, USAGE_MIN};
    use axum::http::{HeaderMap, HeaderValue, header};

    const TITLE: CharSpec = CharSpec::text(75);
    const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };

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
    fn one_error_names_its_field() {
        let ApiError::BadRequest { message, .. } = error("event_id", "nope") else { panic!("400 expected") };
        assert_eq!(message.extra.get("event_id"), Some(&serde_json::json!(["nope"])));
        assert_eq!(message.general, Vec::<Value>::new());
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
        int(&body, "k", "karma", (true, KARMA_MIN), false, &mut out, &mut errors);
        int(&body, "n", "karma2", (true, KARMA_MIN), false, &mut out, &mut errors);
        int(&body, "u", "usage_count", (false, USAGE_MIN), false, &mut out, &mut errors);
        int(&body, "gone", "karma3", (false, KARMA_MIN), true, &mut out, &mut errors);
        int(&body, "gone2", "karma4", (false, KARMA_MIN), false, &mut out, &mut errors);
        boolean(&body, "b", true, &mut out, &mut errors);
        boolean(&body, "bad", true, &mut out, &mut errors);
        assert_eq!(out.get("karma2"), Some(&Val::Int(None)));
        assert_eq!(out.get("b"), Some(&Val::Bool(true)));
        assert_eq!(out.get("karma4"), None);
        assert_eq!(
            Value::Object(errors.0),
            serde_json::json!({
                "k": ["Ensure this value is greater than or equal to 1."],
                "u": [NULL],
                "gone": [REQUIRED],
                "bad": ["Must be a valid boolean."],
            })
        );
    }
}
