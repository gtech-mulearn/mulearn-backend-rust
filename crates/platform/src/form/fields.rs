//! DRF's field validators: each takes one parsed value and answers the
//! clean value or DRF's message.

use chrono::{NaiveDate, NaiveDateTime};
use serde_json::{Map, Value};

use super::{BLANK, NULL};
use crate::py;

/// DRF's `PrimaryKeyRelatedField` on `table` (an `id` primary key; the name
/// comes from code, never from a request). `Ok(None)` is null, which an
/// empty string also is; without `allow_null` that is the null message.
/// `Err` holds the field's message. The row found is read `FOR SHARE`, so
/// inside a transaction no one can delete it before the commit.
pub async fn primary_key_field<'e, E>(
    executor: E,
    table: &str,
    value: &Value,
    allow_null: bool,
) -> sqlx::Result<Result<Option<String>, String>>
where
    E: sqlx::Executor<'e, Database = sqlx::MySql>,
{
    let pk = match pk_text(value, allow_null) {
        Ok(Some(pk)) => pk,
        other => return Ok(other),
    };
    let sql = format!("SELECT id FROM `{table}` WHERE id = ? FOR SHARE");
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&pk).fetch_optional(executor).await?;
    Ok(found.map(Some).ok_or_else(|| no_such_pk(&pk)))
}

/// The key a `PrimaryKeyRelatedField` looks up for `value`: `Ok(None)` for
/// null or `""` when `allow_null`, else DRF's message.
///
/// ```
/// use platform::form::pk_text;
/// use serde_json::json;
/// assert_eq!(pk_text(&json!("r-1"), false), Ok(Some("r-1".into())));
/// assert_eq!(pk_text(&json!(7), false), Ok(Some("7".into())));
/// assert_eq!(pk_text(&json!(""), true), Ok(None));
/// assert_eq!(pk_text(&json!(null), false), Err("This field may not be null.".into()));
/// assert_eq!(pk_text(&json!(true), true), Err("Incorrect type. Expected pk value, received bool.".into()));
/// ```
///
/// # Errors
/// DRF's null or type message.
pub fn pk_text(value: &Value, allow_null: bool) -> Result<Option<String>, String> {
    match value {
        Value::Null => {
            if allow_null {
                Ok(None)
            } else {
                Err(NULL.to_owned())
            }
        }
        Value::String(s) if s.is_empty() => {
            if allow_null {
                Ok(None)
            } else {
                Err(NULL.to_owned())
            }
        }
        Value::Bool(_) => Err("Incorrect type. Expected pk value, received bool.".to_owned()),
        other => Ok(Some(py::to_str(other))),
    }
}

/// DRF's message for a key no row has.
///
/// ```
/// assert_eq!(platform::form::no_such_pk("x"), "Invalid pk \"x\" - object does not exist.");
/// ```
pub fn no_such_pk(pk: &str) -> String {
    format!("Invalid pk \"{pk}\" - object does not exist.")
}

/// Options of a DRF `CharField`.
#[derive(Debug, Clone, Copy)]
pub struct CharSpec {
    /// `max_length`.
    pub max_length: Option<usize>,
    /// `allow_null`.
    pub allow_null: bool,
    /// `allow_blank`.
    pub allow_blank: bool,
    /// `trim_whitespace` (DRF default: true).
    pub trim: bool,
}

impl CharSpec {
    /// A required text column: no null, no blank, trimmed.
    pub const fn text(max_length: usize) -> Self {
        Self { max_length: Some(max_length), allow_null: false, allow_blank: false, trim: true }
    }

    /// A `null=True, blank=True` model column.
    pub const fn optional(max_length: usize) -> Self {
        Self { max_length: Some(max_length), allow_null: true, allow_blank: true, trim: true }
    }
}

fn char_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Validates one `CharField` value.
///
/// ```
/// use platform::form::{char_field, CharSpec};
/// use serde_json::json;
/// assert_eq!(char_field(&json!("  ab "), &CharSpec::text(5)), Ok(Some("ab".into())));
/// assert_eq!(char_field(&json!("   "), &CharSpec::optional(5)), Ok(Some(String::new())));
/// assert!(char_field(&json!(true), &CharSpec::text(5)).is_err());
/// assert!(char_field(&json!("abcdef"), &CharSpec::text(5)).is_err());
/// ```
pub fn char_field(v: &Value, spec: &CharSpec) -> Result<Option<String>, String> {
    if v.is_null() {
        return if spec.allow_null { Ok(None) } else { Err(NULL.into()) };
    }
    let raw = char_text(v).ok_or_else(|| "Not a valid string.".to_owned())?;
    let value = if spec.trim { py::strip(&raw).to_owned() } else { raw };
    if value.is_empty() {
        return if spec.allow_blank { Ok(Some(String::new())) } else { Err(BLANK.into()) };
    }
    if let Some(max) = spec.max_length
        && value.chars().count() > max
    {
        return Err(format!("Ensure this field has no more than {max} characters."));
    }
    if value.contains('\0') {
        return Err("Null characters are not allowed.".into());
    }
    Ok(Some(value))
}

/// Validates one `BooleanField` value.
///
/// ```
/// use platform::form::boolean_field;
/// use serde_json::json;
/// assert_eq!(boolean_field(&json!("yes"), false), Ok(Some(true)));
/// assert_eq!(boolean_field(&json!(0), false), Ok(Some(false)));
/// assert!(boolean_field(&json!("maybe"), false).is_err());
/// ```
pub fn boolean_field(v: &Value, allow_null: bool) -> Result<Option<bool>, String> {
    const T: [&str; 13] = ["t", "T", "y", "Y", "yes", "Yes", "YES", "true", "True", "TRUE", "on", "On", "ON"];
    const F: [&str; 13] = ["f", "F", "n", "N", "no", "No", "NO", "false", "False", "FALSE", "off", "Off", "OFF"];
    let invalid = || Err("Must be a valid boolean.".to_owned());
    match v {
        Value::Null => {
            if allow_null {
                Ok(None)
            } else {
                Err(NULL.into())
            }
        }
        Value::Bool(b) => Ok(Some(*b)),
        Value::Number(n) => match n.as_f64() {
            Some(1.0) => Ok(Some(true)),
            Some(0.0) => Ok(Some(false)),
            _ => invalid(),
        },
        Value::String(s) if T.contains(&s.as_str()) || s == "1" => Ok(Some(true)),
        Value::String(s) if F.contains(&s.as_str()) || s == "0" => Ok(Some(false)),
        Value::String(s) if allow_null && ["null", "Null", "NULL", ""].contains(&s.as_str()) => Ok(None),
        _ => invalid(),
    }
}

/// Validates one nullable `DateField` value (`YYYY-MM-DD`, 1–2 digit month and day).
///
/// ```
/// use platform::form::date_field;
/// use serde_json::json;
/// assert_eq!(date_field(&json!("2001-2-3")).unwrap().unwrap().to_string(), "2001-02-03");
/// assert!(date_field(&json!("03/02/2001")).is_err());
/// ```
pub fn date_field(v: &Value) -> Result<Option<NaiveDate>, String> {
    let wrong = || "Date has wrong format. Use one of these formats instead: YYYY-MM-DD.".to_owned();
    let s = match v {
        Value::Null => return Ok(None),
        Value::String(s) => s.as_str(),
        _ => return Err(wrong()),
    };
    crate::time::parse_date(s).map(Some).ok_or_else(wrong)
}

/// Validates one non-null `IntegerField` value with optional bounds. DRF
/// strips a trailing `.0` (`re_decimal`) before Python's `int()`, so `5.0`
/// is 5; a bool or any other fraction is refused.
///
/// ```
/// use platform::form::integer_field;
/// use serde_json::json;
/// assert_eq!(integer_field(&json!(" 7 "), Some(1), Some(90)), Ok(7));
/// assert_eq!(integer_field(&json!(5.0), Some(1), Some(90)), Ok(5));
/// assert_eq!(integer_field(&json!(true), None, None).unwrap_err(), "A valid integer is required.");
/// assert_eq!(integer_field(&json!(0), Some(1), None).unwrap_err(), "Ensure this value is greater than or equal to 1.");
/// assert_eq!(integer_field(&json!("91"), None, Some(90)).unwrap_err(), "Ensure this value is less than or equal to 90.");
/// ```
pub fn integer_field(v: &Value, min: Option<i64>, max: Option<i64>) -> Result<i64, String> {
    let text = match v {
        Value::String(s) if s.chars().count() > 1000 => return Err("String value too large.".into()),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => py::to_str(other),
    };
    let n = py::int(strip_decimal(&text)).ok_or_else(|| "A valid integer is required.".to_owned())?;
    if let Some(max) = max
        && n > i128::from(max)
    {
        return Err(format!("Ensure this value is less than or equal to {max}."));
    }
    if let Some(min) = min
        && n < i128::from(min)
    {
        return Err(format!("Ensure this value is greater than or equal to {min}."));
    }
    i64::try_from(n).map_err(|_| "A valid integer is required.".to_owned())
}

/// DRF's `re_decimal.sub('', text)`: drops a final `\.0*\s*`.
fn strip_decimal(text: &str) -> &str {
    let trimmed = text.trim_end_matches(char::is_whitespace);
    let zeros = trimmed.trim_end_matches('0');
    zeros.strip_suffix('.').unwrap_or(text)
}

/// DRF 3.14's `DateTimeField` message for text it cannot read.
pub const DATETIME_WRONG: &str =
    "Datetime has wrong format. Use one of these formats instead: YYYY-MM-DDThh:mm[:ss[.uuuuuu]][+HH:MM|-HH:MM|Z].";

/// Validates one non-null `DateTimeField` value as naive UTC: Django's
/// `parse_datetime` (a bare date is midnight), an offset converted to UTC.
/// Null is the caller's to refuse.
///
/// ```
/// use platform::form::datetime_field;
/// use serde_json::json;
/// let t = |v| datetime_field(&v).map(|t| t.to_string());
/// assert_eq!(t(json!("2026-12-25T10:00+05:30")).unwrap(), "2026-12-25 04:30:00");
/// assert_eq!(t(json!("2026-12-25")).unwrap(), "2026-12-25 00:00:00");
/// assert!(t(json!("2026-02-30T10:00")).is_err());
/// assert!(t(json!(5)).is_err());
/// ```
pub fn datetime_field(v: &Value) -> Result<NaiveDateTime, String> {
    v.as_str().and_then(crate::dateparse::parse_datetime).ok_or_else(|| DATETIME_WRONG.to_owned())
}

/// Validates one `UUIDField` value; returns the hyphenated lower-case form.
/// The error is DRF 3.14's `UUIDField` message, which does not echo the value.
///
/// ```
/// use platform::form::uuid_field;
/// use serde_json::json;
/// let id = "{6F1C2D3E-0000-4000-8000-0000000000AB}";
/// assert_eq!(uuid_field(&json!(id)).unwrap(), "6f1c2d3e-0000-4000-8000-0000000000ab");
/// assert_eq!(uuid_field(&json!("nope")).unwrap_err(), "Must be a valid UUID.");
/// ```
pub fn uuid_field(v: &Value) -> Result<String, String> {
    let invalid = || "Must be a valid UUID.".to_owned();
    let n: u128 = match v {
        Value::String(s) => {
            let hex = s.replace("urn:", "").replace("uuid:", "");
            let hex = hex.trim_matches(|c| c == '{' || c == '}').replace('-', "");
            if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(invalid());
            }
            u128::from_str_radix(&hex, 16).map_err(|_| invalid())?
        }
        Value::Number(n) => n.as_u64().map(u128::from).ok_or_else(invalid)?,
        Value::Bool(b) => u128::from(*b),
        _ => return Err(invalid()),
    };
    let h = format!("{n:032x}");
    Ok(format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32]))
}

/// Django's `EmailValidator` for ASCII addresses (no quoted local parts,
/// no IDN): the forms the dashboard can send.
///
/// ```
/// use platform::form::email_ok;
/// assert!(email_ok("a.b+c@mulearn.org"));
/// assert!(email_ok("me@localhost"));
/// assert!(!email_ok("a..b@x.org"));
/// assert!(!email_ok("a@-x.org"));
/// assert!(!email_ok("a@x"));
/// ```
pub fn email_ok(value: &str) -> bool {
    if value.is_empty() || value.len() > 320 {
        return false;
    }
    let Some((user, domain)) = value.rsplit_once('@') else { return false };
    let atom =
        |a: &str| !a.is_empty() && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"-!#$%&'*+/=?^_`{}|~".contains(&b));
    if !user.split('.').all(atom) {
        return false;
    }
    if domain == "localhost" {
        return true;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    let Some((tld, rest)) = labels.split_last() else { return false };
    let label = |l: &str| {
        (1..=63).contains(&l.len())
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    !rest.is_empty()
        && rest.iter().all(|l| label(l))
        && (2..=63).contains(&tld.len())
        && tld.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !tld.ends_with('-')
}

/// DRF's `ListField(child=...)` items: each through `child`, in order. The
/// errors are keyed by the item's index, as DRF reports them
/// (`{"0": ["message"]}`).
///
/// ```
/// use platform::form::{CharSpec, char_field, list_items};
/// use serde_json::json;
/// let spec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
/// let child = |v: &serde_json::Value| char_field(v, &spec);
/// assert_eq!(list_items(&[json!(" a "), json!(5)], child), Ok(vec![Some("a".into()), Some("5".into())]));
/// assert_eq!(list_items(&[json!("a"), json!("")], child), Err(json!({"1": ["This field may not be blank."]})));
/// ```
pub fn list_items<T>(items: &[Value], child: impl Fn(&Value) -> Result<T, String>) -> Result<Vec<T>, Value> {
    let mut clean = Vec::with_capacity(items.len());
    let mut errors = Map::new();
    for (i, item) in items.iter().enumerate() {
        match child(item) {
            Ok(v) => clean.push(v),
            Err(message) => {
                errors.insert(i.to_string(), Value::Array(vec![Value::String(message)]));
            }
        }
    }
    if errors.is_empty() { Ok(clean) } else { Err(Value::Object(errors)) }
}

/// Django's `URLValidator` message.
pub const INVALID_URL: &str = "Enter a valid URL.";

/// A link the pages may put in an `href`: `http://` or `https://` (any
/// case), a host, and no white space or control characters. Other schemes
/// (`javascript:`, `data:`) and scheme-less text are refused.
///
/// ```
/// use platform::form::http_url_ok;
/// assert!(http_url_ok("https://mulearn.org/ig?x=1"));
/// assert!(http_url_ok("HTTP://localhost:8000"));
/// assert!(!http_url_ok("javascript:alert(1)"));
/// assert!(!http_url_ok("https://"));
/// assert!(!http_url_ok("https:///path"));
/// assert!(!http_url_ok("mulearn.org"));
/// assert!(!http_url_ok("https://a b.org"));
/// ```
pub fn http_url_ok(value: &str) -> bool {
    let lower = value.get(..8).unwrap_or(value).to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &value[8..]
    } else if lower.starts_with("http://") {
        &value[7..]
    } else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}
