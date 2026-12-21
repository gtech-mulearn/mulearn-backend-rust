//! The fields of an achievement as create and update read them: Django's
//! own parsing of `has_vc` and `tags` (form bodies send text), then the
//! column limits Django never checked (W2-IGA-26), raster-free icon links
//! (Q11, W2-IGA-46) and a list for `tags`, read once from a form body
//! (W2-IGA-25).

use platform::form::{Body, CharSpec, Errors, INVALID_URL, NULL, boolean_field, char_field, http_url_ok};
use platform::py;
use serde_json::Value;

/// The keys create needs, in Django's order.
pub const REQUIRED: [&str; 5] = ["name", "description", "tags", "type", "has_vc"];

/// The keys update takes. `is_active` is accepted and ignored: the
/// dashboard sends it and Django's strict serializer refused every edit
/// (Q12, W2-IGA-24). `id` and the audit columns are not written (W2-IGA-27).
pub const EDITABLE: [&str; 9] =
    ["name", "description", "icon", "has_vc", "tags", "type", "template_id", "level_id", "is_active"];

const NAME: CharSpec = CharSpec::text(75);
const DESCRIPTION: CharSpec = CharSpec::text(300);
const KIND: CharSpec = CharSpec::text(36);
const TEMPLATE: CharSpec = CharSpec::optional(100);
const ICON: CharSpec = CharSpec { max_length: Some(100), allow_null: false, allow_blank: true, trim: true };

/// The fields a body sets; `None` leaves a column as it is.
#[derive(Debug, Default, PartialEq)]
pub struct Fields {
    /// `name`.
    pub name: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// A sent icon link; blank keeps the icon, as Django did.
    pub icon: Option<String>,
    /// `has_vc`.
    pub has_vc: Option<bool>,
    /// `tags`, a list.
    pub tags: Option<Value>,
    /// `type`.
    pub kind: Option<String>,
    /// `template_id`; `Some(None)` clears it.
    pub template_id: Option<Option<String>>,
    /// `level_id`; `Some(None)` clears it.
    pub level_id: Option<Option<String>>,
}

/// Django's `has_vc` parse: text is true for `true`, `1` or `yes` in any
/// case; anything else is a `BooleanField`.
///
/// ```
/// use achievements::achievement::form::has_vc;
/// use serde_json::json;
/// assert_eq!(has_vc(&json!("YES")), Ok(true));
/// assert_eq!(has_vc(&json!("maybe")), Ok(false));
/// assert_eq!(has_vc(&json!(1)), Ok(true));
/// assert!(has_vc(&json!(null)).is_err() && has_vc(&json!(2)).is_err());
/// ```
pub fn has_vc(v: &Value) -> Result<bool, String> {
    match v {
        Value::String(s) => Ok(["true", "1", "yes"].contains(&s.to_lowercase().as_str())),
        other => boolean_field(other, false).map(|b| b.unwrap_or(false)),
    }
}

/// Django's `tags` parse: JSON text is decoded (unreadable text is `[]`);
/// the result must be a list.
///
/// ```
/// use achievements::achievement::form::tags;
/// use serde_json::json;
/// assert_eq!(tags(&json!(r#"["a","b"]"#)), Ok(json!(["a", "b"])));
/// assert_eq!(tags(&json!("not json")), Ok(json!([])));
/// assert_eq!(tags(&json!(["x"])), Ok(json!(["x"])));
/// assert!(tags(&json!({"a": 1})).is_err() && tags(&json!("5")).is_err() && tags(&json!(null)).is_err());
/// ```
pub fn tags(v: &Value) -> Result<Value, String> {
    let parsed = match v {
        Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| Value::Array(Vec::new())),
        other => other.clone(),
    };
    match parsed {
        Value::Array(_) => Ok(parsed),
        Value::Null => Err(NULL.to_owned()),
        other => Err(format!("Expected a list of items but got type \"{}\".", py::type_name(&other))),
    }
}

/// An icon link: blank, the icon already stored, or an `http(s)` URL.
fn icon(v: &Value, current: Option<&str>) -> Result<String, String> {
    let text = char_field(v, &ICON)?.unwrap_or_default();
    if text.is_empty() || Some(text.as_str()) == current || http_url_ok(&text) {
        Ok(text)
    } else {
        Err(INVALID_URL.to_owned())
    }
}

/// The level a body names: truthy text, or `None` to clear.
fn level(v: &Value) -> Option<String> {
    py::truthy(v).then(|| py::to_str(v))
}

/// Reads the fields `body` sends. `current_icon` is the stored icon of an
/// achievement being edited.
///
/// # Errors
/// DRF-shaped field errors.
pub fn read(body: &Body, current_icon: Option<&str>) -> Result<Fields, Errors> {
    let mut e = Errors::default();
    let text = |key: &str, spec: &CharSpec, e: &mut Errors| kept(key, body.get(key).map(|v| char_field(v, spec)), e);
    let f = Fields {
        name: text("name", &NAME, &mut e).flatten(),
        description: text("description", &DESCRIPTION, &mut e).flatten(),
        kind: text("type", &KIND, &mut e).flatten(),
        template_id: text("template_id", &TEMPLATE, &mut e),
        icon: kept("icon", body.get("icon").map(|v| icon(v, current_icon)), &mut e),
        has_vc: kept("has_vc", body.get("has_vc").map(has_vc), &mut e),
        tags: kept("tags", body.get("tags").map(tags), &mut e),
        level_id: body.get("level_id").map(level),
    };
    if e.is_empty() { Ok(f) } else { Err(e) }
}

/// A sent field's value, or its error noted under `key`.
fn kept<T>(key: &str, sent: Option<Result<T, String>>, errors: &mut Errors) -> Option<T> {
    match sent? {
        Ok(v) => Some(v),
        Err(message) => {
            errors.add(key, message);
            None
        }
    }
}

/// Create's missing keys, in Django's order.
pub fn missing(body: &Body) -> Vec<&'static str> {
    REQUIRED.into_iter().filter(|k| body.get(k).is_none()).collect()
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
