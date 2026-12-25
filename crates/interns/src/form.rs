//! DRF field rules the intern serializers share that the platform's form
//! helpers do not cover: `ChoiceField`, `DecimalField` precision and
//! nested `many=True` serializers.

use platform::form::{BLANK, CharSpec, NULL, REQUIRED, UNKNOWN, char_field};
use platform::py;
use serde_json::{Map, Value, json};

/// A `ChoiceField` over `choices`: DRF compares `str(value)`.
///
/// ```
/// use interns::form::choice;
/// use serde_json::json;
/// assert_eq!(choice(&json!("WFH"), &["SICK", "WFH"]), Ok("WFH".into()));
/// assert_eq!(choice(&json!(1), &["SICK"]).unwrap_err(), "\"1\" is not a valid choice.");
/// assert_eq!(choice(&json!(null), &["SICK"]).unwrap_err(), "This field may not be null.");
/// ```
///
/// # Errors
/// DRF's null and invalid-choice messages.
pub fn choice(v: &Value, choices: &[&str]) -> Result<String, String> {
    if v.is_null() {
        return Err(NULL.into());
    }
    let text = py::to_str(v);
    if choices.contains(&text.as_str()) { Ok(text) } else { Err(format!("\"{text}\" is not a valid choice.")) }
}

/// A `DecimalField(max_digits, decimal_places)` value: the quantized text
/// (`"8.50"`) and the value in hundredths, for comparisons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decimal {
    /// The text DRF stores and shows, with exactly `decimal_places` digits.
    pub text: String,
    /// The value times 100 (`decimal_places` is 2 in this module).
    pub hundredths: i64,
}

/// DRF's `DecimalField.to_internal_value` with two decimal places and
/// `max_digits` digits in all. Exponent forms (`1e1`) are refused.
///
/// ```
/// use interns::form::decimal;
/// use serde_json::json;
/// assert_eq!(decimal(&json!("8.5"), 4).unwrap().text, "8.50");
/// assert_eq!(decimal(&json!(24), 4).unwrap().hundredths, 2400);
/// assert_eq!(decimal(&json!("-0.25"), 4).unwrap().hundredths, -25);
/// assert_eq!(decimal(&json!("100"), 4).unwrap_err(), "Ensure that there are no more than 2 digits before the decimal point.");
/// assert_eq!(decimal(&json!("1234.5"), 4).unwrap_err(), "Ensure that there are no more than 4 digits in total.");
/// assert_eq!(decimal(&json!("8.125"), 4).unwrap_err(), "Ensure that there are no more than 2 decimal places.");
/// assert_eq!(decimal(&json!("x"), 4).unwrap_err(), "A valid number is required.");
/// ```
///
/// # Errors
/// DRF's messages.
pub fn decimal(v: &Value, max_digits: usize) -> Result<Decimal, String> {
    let invalid = || "A valid number is required.".to_owned();
    let text = match v {
        Value::Number(n) => n.to_string(),
        Value::String(s) if s.chars().count() > 1000 => return Err("String value too large.".into()),
        Value::String(s) => py::strip(s).to_owned(),
        _ => return Err(invalid()),
    };
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(&text)),
    };
    let (whole, frac) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if (whole.is_empty() && frac.is_empty()) || !whole.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let digits = format!("{whole}{frac}");
    let significant = digits.trim_start_matches('0').len().max(1);
    let places = frac.len();
    let (total, before) = if significant > places { (significant, significant - places) } else { (places, 0) };
    if total > max_digits {
        return Err(format!("Ensure that there are no more than {max_digits} digits in total."));
    }
    if places > 2 {
        return Err("Ensure that there are no more than 2 decimal places.".into());
    }
    if before > max_digits - 2 {
        return Err(format!("Ensure that there are no more than {} digits before the decimal point.", max_digits - 2));
    }
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let frac = format!("{frac:0<2}");
    let magnitude: i64 = format!("{whole}{frac}").parse().map_err(|_| invalid())?;
    let sign = if negative && magnitude != 0 { "-" } else { "" };
    Ok(Decimal { text: format!("{sign}{whole}.{frac}"), hundredths: if negative { -magnitude } else { magnitude } })
}

/// The `{"non_field_errors": [text]}` of a nested serializer.
fn non_field(text: &str) -> Value {
    json!({"non_field_errors": [text]})
}

/// One item of a `many=True` nested serializer, read by `child`: a JSON
/// object whose keys are all in `fields` (the project's strict
/// serializers), else DRF's item error.
fn item<T>(
    v: &Value,
    fields: &[&str],
    child: &impl Fn(&Map<String, Value>) -> Result<T, Map<String, Value>>,
) -> Result<T, Value> {
    let Value::Object(map) = v else {
        return Err(non_field(&format!("Invalid data. Expected a dictionary, but got {}.", py::type_name(v))));
    };
    let unknown: Map<String, Value> =
        map.keys().filter(|k| !fields.contains(&k.as_str())).map(|k| (k.clone(), json!([UNKNOWN]))).collect();
    if !unknown.is_empty() {
        return Err(Value::Object(unknown));
    }
    child(map).map_err(Value::Object)
}

/// A `many=True, allow_null=True` nested serializer: `None` for null, the
/// items when every one is valid, else DRF's error (one object per item,
/// `{}` for the valid ones; or the not-a-list error).
///
/// ```
/// use interns::form::many;
/// use serde_json::{json, Map, Value};
/// let child = |m: &Map<String, Value>| m.get("id").and_then(Value::as_str).map(str::to_owned)
///     .ok_or_else(|| json!({"id": ["This field is required."]}).as_object().unwrap().clone());
/// assert_eq!(many(&json!([{"id": "a"}]), &["id"], child), Ok(Some(vec!["a".to_owned()])));
/// assert_eq!(many(&json!(null), &["id"], child), Ok(None));
/// assert_eq!(many(&json!([{"id": "a"}, {}]), &["id"], child).unwrap_err(), json!([{}, {"id": ["This field is required."]}]));
/// assert_eq!(many(&json!("x"), &["id"], child).unwrap_err(),
///     json!({"non_field_errors": ["Expected a list of items but got type \"str\"."]}));
/// ```
///
/// # Errors
/// DRF's error value for the field.
pub fn many<T>(
    v: &Value,
    fields: &[&str],
    child: impl Fn(&Map<String, Value>) -> Result<T, Map<String, Value>>,
) -> Result<Option<Vec<T>>, Value> {
    let items = match v {
        Value::Null => return Ok(None),
        Value::Array(items) => items,
        other => {
            return Err(non_field(&format!("Expected a list of items but got type \"{}\".", py::type_name(other))));
        }
    };
    let mut clean = Vec::with_capacity(items.len());
    let mut errors = Vec::with_capacity(items.len());
    for v in items {
        match item(v, fields, &child) {
            Ok(t) => {
                clean.push(t);
                errors.push(json!({}));
            }
            Err(e) => errors.push(e),
        }
    }
    if clean.len() == items.len() { Ok(Some(clean)) } else { Err(Value::Array(errors)) }
}

/// A required `CharField` with no length limit: no null, no blank, trimmed.
const PLAIN: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// A required `CharField` of a nested object (no blank, trimmed).
///
/// # Errors
/// DRF's message.
pub fn required_text(map: &Map<String, Value>, key: &str) -> Result<String, String> {
    let v = map.get(key).ok_or_else(|| REQUIRED.to_owned())?;
    char_field(v, &PLAIN)?.ok_or_else(|| BLANK.to_owned())
}

/// A `DateField` of a request body (`allow_null=False`); `Ok(None)` when an
/// optional one is missing.
///
/// ```
/// use interns::form::date;
/// let body = platform::form::Body::from_json(serde_json::json!({"a": "2026-03-01", "n": null}).as_object().unwrap().clone());
/// assert_eq!(date(&body, "a", true).unwrap().unwrap().to_string(), "2026-03-01");
/// assert_eq!(date(&body, "b", true).unwrap_err(), "This field is required.");
/// assert_eq!(date(&body, "b", false), Ok(None));
/// assert_eq!(date(&body, "n", false).unwrap_err(), "This field may not be null.");
/// ```
///
/// # Errors
/// DRF's message.
pub fn date(body: &platform::form::Body, key: &str, required: bool) -> Result<Option<chrono::NaiveDate>, String> {
    match body.get(key) {
        None if required => Err(REQUIRED.into()),
        None => Ok(None),
        Some(Value::Null) => Err(NULL.into()),
        Some(v) => platform::form::date_field(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_count_digits_as_drf() {
        assert_eq!(decimal(&json!("0.5"), 4).unwrap(), Decimal { text: "0.50".into(), hundredths: 50 });
        assert_eq!(decimal(&json!("00.50"), 4).unwrap().text, "0.50");
        assert_eq!(decimal(&json!(" +7 "), 4).unwrap().text, "7.00");
        assert_eq!(decimal(&json!("-0"), 4).unwrap(), Decimal { text: "0.00".into(), hundredths: 0 });
        assert_eq!(decimal(&json!(".5"), 4).unwrap().hundredths, 50);
        assert_eq!(decimal(&json!("99.99"), 4).unwrap().hundredths, 9999);
        assert!(decimal(&json!("8.500"), 4).is_err());
        assert!(
            decimal(&json!(true), 4).is_err() && decimal(&json!("."), 4).is_err() && decimal(&json!("1e1"), 4).is_err()
        );
        assert_eq!(decimal(&json!("x".repeat(1001)), 4).unwrap_err(), "String value too large.");
    }

    #[test]
    fn nested_items_are_strict() {
        let child = |m: &Map<String, Value>| {
            required_text(m, "id").map_err(|e| json!({"id": [e]}).as_object().unwrap().clone())
        };
        assert_eq!(many(&json!([{"id": " a "}]), &["id"], child), Ok(Some(vec!["a".to_owned()])));
        assert_eq!(
            many(&json!([{"id": "a", "x": 1}]), &["id"], child).unwrap_err(),
            json!([{"x": ["Unknown field."]}])
        );
        assert_eq!(
            many(&json!([5]), &["id"], child).unwrap_err(),
            json!([{"non_field_errors": ["Invalid data. Expected a dictionary, but got int."]}])
        );
        assert_eq!(
            many(&json!([{"id": ""}]), &["id"], child).unwrap_err(),
            json!([{"id": ["This field may not be blank."]}])
        );
        assert_eq!(
            many(&json!([{"id": null}]), &["id"], child).unwrap_err(),
            json!([{"id": ["This field may not be null."]}])
        );
        assert_eq!(many(&json!([]), &["id"], child), Ok(Some(vec![])));
        assert_eq!(
            many(&json!({}), &["id"], child).unwrap_err(),
            json!({"non_field_errors": ["Expected a list of items but got type \"dict\"."]})
        );
    }
}
