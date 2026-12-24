//! Request bodies and field checks with Django REST framework's rules and
//! messages, so a migrated write route fails with the same 400 bodies.
//!
//! DRF parses `application/json` and `application/x-www-form-urlencoded`;
//! a request without a content type, or with an empty body, has no data.
//! Field errors are lists of strings keyed by field name.
//!
//! [`fields`] holds the per-field validators (`CharField`, `BooleanField`,
//! `ListField`, `PrimaryKeyRelatedField`, ...), re-exported here.

mod fields;
pub mod multipart;

use std::collections::HashMap;

use http::HeaderMap;
use serde_json::{Map, Value};

pub use self::fields::*;
use crate::envelope::{ApiError, Message};
use crate::py;

/// "This field is required."
pub const REQUIRED: &str = "This field is required.";
/// "This field may not be null."
pub const NULL: &str = "This field may not be null.";
/// "This field may not be blank."
pub const BLANK: &str = "This field may not be blank.";
/// The strict serializers' "Unknown field.".
pub const UNKNOWN: &str = "Unknown field.";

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

    /// Takes a field out, as if the body had not sent it; the others keep
    /// their order.
    ///
    /// ```
    /// use platform::form::Body;
    /// use serde_json::json;
    /// let mut body = Body::from_json(json!({"a": 1, "b": 2, "c": 3}).as_object().unwrap().clone());
    /// assert_eq!(body.remove("b"), Some(json!(2)));
    /// assert_eq!(body.remove("b"), None);
    /// assert_eq!(body.keys().collect::<Vec<_>>(), ["a", "c"]);
    /// ```
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.lists.remove(key);
        let mut taken = None;
        self.data = std::mem::take(&mut self.data)
            .into_iter()
            .filter_map(|(k, v)| {
                if k == key {
                    taken = Some(v);
                    None
                } else {
                    Some((k, v))
                }
            })
            .collect();
        taken
    }

    /// The body's keys in order; a form's repeated key once.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.data.keys().map(String::as_str)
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

    /// [`parse`](Self::parse) for a view that reads its body as an object:
    /// any other JSON is DRF's 400 (Django's views answered 500 on it).
    ///
    /// ```
    /// use axum::http::{HeaderMap, HeaderValue, header};
    /// use platform::form::Body;
    /// let mut h = HeaderMap::new();
    /// h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    /// assert_eq!(Body::parse_object(&h, br#"{"a": 1}"#).unwrap().get("a"), Some(&serde_json::json!(1)));
    /// assert!(Body::parse_object(&h, b"[1]").is_err());
    /// assert!(Body::parse_object(&h, b"null").is_err());
    /// ```
    ///
    /// # Errors
    /// The parse error, or the shape error as the general message.
    pub fn parse_object(headers: &HeaderMap, bytes: &[u8]) -> Result<Self, ApiError> {
        let body = Self::parse(headers, bytes)?;
        match body.shape_errors() {
            Some(e) => Err(e.into_general_error()),
            None => Ok(body),
        }
    }

    /// The project's strict serializers (`mulearnbackend/__init__.py`):
    /// every body key outside `allowed`, each with "Unknown field.", or
    /// `None`. Django lists them from a set, in no set order; these keep the
    /// body's order.
    ///
    /// ```
    /// use platform::form::Body;
    /// use serde_json::json;
    /// let body = Body::from_json(json!({"name": "x", "id": 1, "is_admin": true}).as_object().unwrap().clone());
    /// let e = body.unknown_fields(&["name"]).unwrap();
    /// assert_eq!(serde_json::Value::Object(e.0), json!({"id": ["Unknown field."], "is_admin": ["Unknown field."]}));
    /// assert!(body.unknown_fields(&["name", "id", "is_admin"]).is_none());
    /// ```
    pub fn unknown_fields(&self, allowed: &[&str]) -> Option<Errors> {
        let mut e = Errors::default();
        for key in self.keys().filter(|k| !allowed.contains(k)) {
            e.add(key, UNKNOWN);
        }
        (!e.is_empty()).then_some(e)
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
#[derive(Debug, Default, PartialEq)]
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

    /// Sets a field's errors to a nested object, as a `ListField` reports
    /// its items (`{"0": ["message"]}`).
    pub fn set(&mut self, field: &str, errors: Value) {
        self.0.insert(field.to_owned(), errors);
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

    /// `CustomResponse(general_message=text, message=serializer.errors)`:
    /// one general line, the field errors beside it.
    pub fn into_message_error_with(self, text: &str) -> ApiError {
        ApiError::BadRequest {
            message: Box::new(Message { general: vec![Value::String(text.to_owned())], extra: self.0 }),
            response: Box::new(serde_json::json!({})),
        }
    }
}

#[cfg(test)]
mod tests;
