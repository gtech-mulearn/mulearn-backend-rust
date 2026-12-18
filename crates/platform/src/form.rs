//! Request bodies and field checks with Django REST framework's rules and
//! messages, so a migrated write route fails with the same 400 bodies.
//!
//! DRF parses `application/json` and `application/x-www-form-urlencoded`;
//! a request without a content type, or with an empty body, has no data.
//! Field errors are lists of strings keyed by field name.

use std::collections::HashMap;

use chrono::NaiveDate;
use http::HeaderMap;
use serde_json::{Map, Value};

use crate::envelope::ApiError;
use crate::py;

/// "This field is required."
pub const REQUIRED: &str = "This field is required.";
/// "This field may not be null."
pub const NULL: &str = "This field may not be null.";
/// "This field may not be blank."
pub const BLANK: &str = "This field may not be blank.";

/// A parsed request body.
#[derive(Debug, Default)]
pub struct Body {
    data: Map<String, Value>,
    form: bool,
    lists: HashMap<String, Vec<String>>,
    /// The JSON body was valid but not an object (DRF: "Invalid data").
    pub non_object: Option<&'static str>,
}

fn media_type(headers: &HeaderMap) -> Option<String> {
    let ct = headers.get(http::header::CONTENT_TYPE)?.to_str().ok()?;
    Some(ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
}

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
    let pk = match value {
        Value::Null => return Ok(if allow_null { Ok(None) } else { Err(NULL.to_owned()) }),
        Value::String(s) if s.is_empty() => return Ok(if allow_null { Ok(None) } else { Err(NULL.to_owned()) }),
        Value::Bool(_) => return Ok(Err("Incorrect type. Expected pk value, received bool.".to_owned())),
        other => py::to_str(other),
    };
    let sql = format!("SELECT id FROM `{table}` WHERE id = ? FOR SHARE");
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&pk).fetch_optional(executor).await?;
    Ok(found.map(Some).ok_or_else(|| format!("Invalid pk \"{pk}\" - object does not exist.")))
}

impl Body {
    /// Parses JSON or form bodies the way DRF's default parsers do.
    pub fn parse(headers: &HeaderMap, bytes: &[u8]) -> Result<Self, ApiError> {
        let Some(mt) = media_type(headers) else { return Ok(Self::default()) };
        if bytes.is_empty() {
            return Ok(Self { form: mt == "application/x-www-form-urlencoded", ..Self::default() });
        }
        match mt.as_str() {
            "application/json" => match serde_json::from_slice::<Value>(bytes) {
                Ok(Value::Object(data)) => Ok(Self { data, ..Self::default() }),
                Ok(other) => Ok(Self { non_object: Some(py::type_name(&other)), ..Self::default() }),
                Err(e) => Err(ApiError::bad(format!("JSON parse error - {e}"))),
            },
            "application/x-www-form-urlencoded" => {
                let mut body = Self { form: true, ..Self::default() };
                for (k, v) in form_urlencoded::parse(bytes) {
                    body.lists.entry(k.to_string()).or_default().push(v.to_string());
                    body.data.insert(k.into_owned(), Value::String(v.into_owned()));
                }
                Ok(body)
            }
            other => Err(ApiError::Unsupported(format!("Unsupported media type \"{other}\" in request."))),
        }
    }

    /// A body from a JSON object (tests and internal callers).
    pub fn from_json(data: Map<String, Value>) -> Self {
        Self { data, ..Self::default() }
    }

    /// The value of a field (the last one for repeated form keys).
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.data.get(key)
    }

    /// True for form-encoded bodies (HTML input rules apply).
    pub fn is_form(&self) -> bool {
        self.form
    }

    /// `request.data.get(key)` when the value is truthy in Python.
    pub fn truthy(&self, key: &str) -> Option<&Value> {
        self.get(key).filter(|v| py::truthy(v))
    }

    /// A list field: every value of a repeated form key, or a JSON array.
    pub fn list(&self, key: &str) -> Option<Result<Vec<Value>, String>> {
        if self.form {
            return self.lists.get(key).map(|vs| Ok(vs.iter().cloned().map(Value::String).collect()));
        }
        self.data.get(key).map(|v| match v {
            Value::Array(items) => Ok(items.clone()),
            Value::Null => Err(NULL.to_owned()),
            other => Err(format!("Expected a list of items but got type \"{}\".", py::type_name(other))),
        })
    }

    /// DRF's error when the JSON body is not an object, as field errors. A
    /// `null` body is DRF's "No data provided" edge case.
    ///
    /// ```
    /// use axum::http::{HeaderMap, HeaderValue, header};
    /// use platform::form::Body;
    /// let mut h = HeaderMap::new();
    /// h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    /// let text = |b: &[u8]| Body::parse(&h, b).unwrap().shape_errors().unwrap().0["non_field_errors"][0].clone();
    /// assert_eq!(text(b"null"), "No data provided");
    /// assert_eq!(text(b"[1]"), "Invalid data. Expected a dictionary, but got list.");
    /// ```
    pub fn shape_errors(&self) -> Option<Errors> {
        self.non_object.map(|t| {
            let mut e = Errors::default();
            let text = match t {
                "NoneType" => "No data provided".to_owned(),
                t => format!("Invalid data. Expected a dictionary, but got {t}."),
            };
            e.add("non_field_errors", text);
            e
        })
    }

    /// [`Self::shape_errors`] as `response=serializer.errors`.
    pub fn shape_error(&self) -> Option<ApiError> {
        self.shape_errors().map(Errors::into_response_error)
    }

    /// One `CharField` read the way DRF's `get_value` reads it: a missing
    /// field is `REQUIRED` when `required`, else `Ok(None)`; in a form body,
    /// an empty value of a field that allows null but not blank is null.
    /// Missing and null both give `Ok(None)`.
    ///
    /// ```
    /// use platform::form::{Body, CharSpec};
    /// use serde_json::json;
    /// let spec = CharSpec { allow_null: true, allow_blank: false, ..CharSpec::text(36) };
    /// let body = Body::from_json(json!({"a": "", "b": " x "}).as_object().unwrap().clone());
    /// assert_eq!(body.char("a", &spec, false), Err("This field may not be blank.".into()));
    /// assert_eq!(body.char("b", &spec, true), Ok(Some("x".into())));
    /// assert_eq!(body.char("c", &spec, true), Err("This field is required.".into()));
    /// assert_eq!(body.char("c", &spec, false), Ok(None));
    /// ```
    pub fn char(&self, key: &str, spec: &CharSpec, required: bool) -> Result<Option<String>, String> {
        let Some(v) = self.get(key) else { return if required { Err(REQUIRED.into()) } else { Ok(None) } };
        if self.form && spec.allow_null && !spec.allow_blank && v.as_str() == Some("") {
            return Ok(None);
        }
        char_field(v, spec)
    }
}

/// Field errors in DRF's shape: `{"field": ["message", ...]}`.
#[derive(Debug, Default)]
pub struct Errors(pub Map<String, Value>);

impl Errors {
    /// Appends a message to a field.
    pub fn add(&mut self, field: &str, message: impl Into<String>) {
        let entry = self.0.entry(field.to_owned()).or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(list) = entry {
            list.push(Value::String(message.into()));
        }
    }

    /// True when no field failed.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `CustomResponse(response=serializer.errors).get_failure_response()`.
    pub fn into_response_error(self) -> ApiError {
        ApiError::bad_response(Value::Object(self.0))
    }

    /// `CustomResponse(message=serializer.errors).get_failure_response()`.
    pub fn into_message_error(self) -> ApiError {
        ApiError::bad_fields(self.0)
    }

    /// `CustomResponse(general_message=serializer.errors).get_failure_response()`.
    pub fn into_general_error(self) -> ApiError {
        ApiError::bad_general(Value::Object(self.0))
    }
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
    let parts: Vec<&str> = s.split('-').collect();
    let ok_digits =
        |p: &str, lo: usize, hi: usize| (lo..=hi).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
    if parts.len() != 3 || !ok_digits(parts[0], 4, 4) || !ok_digits(parts[1], 1, 2) || !ok_digits(parts[2], 1, 2) {
        return Err(wrong());
    }
    let n = |p: &str| p.parse::<u32>().unwrap_or(0);
    NaiveDate::from_ymd_opt(n(parts[0]) as i32, n(parts[1]), n(parts[2])).map(Some).ok_or_else(wrong)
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

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
