//! Pure checks of the company body's values (the `validate_*` methods of
//! `CompanyRegisterSerializer` and `CompanyUpdateSerializer`), with the
//! size caps (W4-COM-12) and the link rule (W4-COM-28).

use platform::form::{Body, Errors, INVALID_URL, boolean_field, http_url_ok};
use serde_json::Value;

/// Bytes a link field may hold (W4-COM-12).
pub const URL_MAX: usize = 2048;

/// Bytes a JSON field (`tech_stack`, `perks`, `testimonials`, `gallery`)
/// may hold once serialized (W4-COM-12).
pub const JSON_MAX: usize = 65_536;

/// The text of a JSON field over [`JSON_MAX`].
pub const JSON_TOO_BIG: &str = "Ensure this value has no more than 65536 bytes.";

/// A link the pages may render: `http(s)://` and at most [`URL_MAX`] bytes.
///
/// ```
/// use companies::form::checks::url;
/// assert_eq!(url("https://acme.io/logo.png"), Ok(()));
/// assert_eq!(url("javascript:alert(1)"), Err("Enter a valid URL.".into()));
/// assert!(url(&format!("https://a.io/{}", "x".repeat(2048))).is_err());
/// ```
///
/// # Errors
/// The field's message.
pub fn url(value: &str) -> Result<(), String> {
    if value.len() > URL_MAX {
        return Err(format!("Ensure this field has no more than {URL_MAX} characters."));
    }
    if http_url_ok(value) { Ok(()) } else { Err(INVALID_URL.to_owned()) }
}

/// A strict boolean flag (W4-COM-11): true when absent; a JSON boolean, or
/// a boolean text in a form body. Django's `bool(...)` took the text
/// `"false"` as true.
///
/// ```
/// use companies::form::checks::flag;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().cloned().unwrap_or_default());
/// assert_eq!(flag(&body(json!({})), "publish"), Ok(true));
/// assert_eq!(flag(&body(json!({"publish": false})), "publish"), Ok(false));
/// assert!(flag(&body(json!({"publish": "false"})), "publish").is_err());
/// ```
///
/// # Errors
/// DRF's boolean error under `key`.
pub fn flag(body: &Body, key: &str) -> Result<bool, Errors> {
    let wrong = || {
        let mut e = Errors::default();
        e.add(key, "Must be a valid boolean.");
        e
    };
    match body.get(key) {
        None => Ok(true),
        Some(Value::Bool(b)) => Ok(*b),
        Some(v) if body.is_form() => boolean_field(v, false).ok().flatten().ok_or_else(wrong),
        Some(_) => Err(wrong()),
    }
}

/// Python's `len(value.split())`.
///
/// ```
/// assert_eq!(companies::form::checks::words("  one two\tthree\n"), 3);
/// assert_eq!(companies::form::checks::words(""), 0);
/// ```
pub fn words(value: &str) -> usize {
    value.split(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)).filter(|w| !w.is_empty()).count()
}

/// `validate_short_pitch`.
///
/// ```
/// use companies::form::checks::short_pitch;
/// assert!(short_pitch(&"w ".repeat(150)).is_ok());
/// assert_eq!(short_pitch(&"w ".repeat(151)).unwrap_err(), "Short pitch must not exceed 150 words.");
/// ```
///
/// # Errors
/// Over 150 words.
pub fn short_pitch(value: &str) -> Result<(), String> {
    if words(value) > 150 { Err("Short pitch must not exceed 150 words.".into()) } else { Ok(()) }
}

/// A `len(value) > max` check with the serializer's own message.
///
/// ```
/// use companies::form::checks::at_most;
/// assert!(at_most("é".repeat(3).as_str(), 3, "Too long.").is_ok());
/// assert_eq!(at_most("abcd", 3, "Too long."), Err("Too long.".into()));
/// ```
///
/// # Errors
/// `message` when longer.
pub fn at_most(value: &str, max: usize, message: &str) -> Result<(), String> {
    if value.chars().count() > max { Err(message.to_owned()) } else { Ok(()) }
}

/// A JSON field's value: `JSONField` parses a form body's text; a JSON
/// body's value is taken as sent.
///
/// ```
/// use companies::form::checks::json_input;
/// use serde_json::json;
/// assert_eq!(json_input(&json!("[1]"), true), Ok(json!([1])));
/// assert_eq!(json_input(&json!("[1]"), false), Ok(json!("[1]")));
/// assert_eq!(json_input(&json!("{x"), true), Err("Value must be valid JSON.".into()));
/// ```
///
/// # Errors
/// Text that is not JSON.
pub fn json_input(value: &Value, form: bool) -> Result<Value, String> {
    match value {
        Value::String(s) if form => serde_json::from_str(s).map_err(|_| "Value must be valid JSON.".to_owned()),
        other => Ok(other.clone()),
    }
}

/// [`JSON_MAX`].
///
/// # Errors
/// [`JSON_TOO_BIG`].
pub fn json_size(value: &Value) -> Result<(), String> {
    if value.to_string().len() > JSON_MAX { Err(JSON_TOO_BIG.to_owned()) } else { Ok(()) }
}

/// Which list rule a JSON field follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListRule {
    /// `tech_stack`: any JSON.
    Any,
    /// `validate_perks`: strings, at most 2000.
    Perks,
    /// `validate_testimonials`: objects, at most 3000.
    Testimonials,
    /// `validate_gallery`: objects, each `image_url` a link.
    Gallery,
}

/// A JSON field's clean value: `null` and `""` are `[]` for the list
/// fields, as the validators return.
///
/// ```
/// use companies::form::checks::{ListRule, json_list};
/// use serde_json::json;
/// assert_eq!(json_list(ListRule::Perks, &json!(null)), Ok(json!([])));
/// assert_eq!(json_list(ListRule::Any, &json!(null)), Ok(json!(null)));
/// assert_eq!(json_list(ListRule::Perks, &json!([1])), Err("Perks must be a list of strings.".into()));
/// assert_eq!(json_list(ListRule::Gallery, &json!([{"image_url": "data:x"}])),
///            Err("Gallery image_url must be an http(s) link.".into()));
/// ```
///
/// # Errors
/// The validator's message.
pub fn json_list(rule: ListRule, value: &Value) -> Result<Value, String> {
    json_size(value)?;
    if rule == ListRule::Any {
        return Ok(value.clone());
    }
    if value.is_null() || value.as_str() == Some("") {
        return Ok(Value::Array(Vec::new()));
    }
    let items = value.as_array();
    match rule {
        ListRule::Perks => {
            let Some(items) = items.filter(|i| i.iter().all(Value::is_string)) else {
                return Err("Perks must be a list of strings.".into());
            };
            if items.len() > 2000 {
                return Err("Perks must not exceed 2000 entries.".into());
            }
        }
        ListRule::Testimonials => {
            let Some(items) = items.filter(|i| i.iter().all(Value::is_object)) else {
                return Err("Testimonials must be a list of testimonial objects.".into());
            };
            if items.len() > 3000 {
                return Err("Testimonials must not exceed 3000 entries.".into());
            }
        }
        ListRule::Gallery => {
            let Some(items) = items.filter(|i| i.iter().all(Value::is_object)) else {
                return Err("Gallery must be a list of gallery item objects.".into());
            };
            let bad_link = |item: &Value| match item.get("image_url") {
                None | Some(Value::Null) => false,
                Some(Value::String(s)) => !s.is_empty() && url(s).is_err(),
                Some(_) => true,
            };
            if items.iter().any(bad_link) {
                return Err("Gallery image_url must be an http(s) link.".into());
            }
        }
        ListRule::Any => {}
    }
    Ok(value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn list_fields_follow_their_validators() {
        assert_eq!(json_list(ListRule::Perks, &json!("")), Ok(json!([])));
        assert_eq!(json_list(ListRule::Perks, &json!(["a", "b"])), Ok(json!(["a", "b"])));
        assert!(json_list(ListRule::Perks, &json!(vec!["x"; 2001])).is_err());
        assert_eq!(
            json_list(ListRule::Testimonials, &json!(["x"])),
            Err("Testimonials must be a list of testimonial objects.".into())
        );
        assert_eq!(
            json_list(ListRule::Testimonials, &json!(vec![json!({}); 3001])),
            Err("Testimonials must not exceed 3000 entries.".into())
        );
        assert_eq!(
            json_list(ListRule::Gallery, &json!({"a": 1})),
            Err("Gallery must be a list of gallery item objects.".into())
        );
        assert!(json_list(ListRule::Gallery, &json!([{"image_url": "https://a.io/x.png"}, {"caption": "c"}])).is_ok());
        assert!(json_list(ListRule::Gallery, &json!([{"image_url": ""}])).is_ok());
        assert!(json_list(ListRule::Gallery, &json!([{"image_url": 5}])).is_err());
        assert_eq!(json_list(ListRule::Any, &json!({"a": 1})), Ok(json!({"a": 1})));
    }

    #[test]
    fn json_fields_are_capped() {
        let big = json!(["x".repeat(JSON_MAX)]);
        assert_eq!(json_list(ListRule::Any, &big), Err(JSON_TOO_BIG.into()));
        assert_eq!(json_list(ListRule::Perks, &big), Err(JSON_TOO_BIG.into()));
        assert!(json_size(&json!(["x".repeat(JSON_MAX - 10)])).is_ok());
    }

    #[test]
    fn links_need_http() {
        assert!(url("http://a.io").is_ok());
        assert!(url("ftp://a.io").is_err());
        assert!(url(&format!("https://a.io/{}", "x".repeat(URL_MAX - 13))).is_ok());
    }
}
