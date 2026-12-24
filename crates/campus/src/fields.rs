//! Field readers the chapter, social-link and showcase bodies share: a field a partial body may leave out
//! ([`sent`]) and DRF's `URLField` with every validator's message ([`url`]).
//!
//! Links are `http(s)` only ([`platform::form::http_url_ok`]): DRF's `URLField` also took `ftp://`, and
//! the showcase's `hero_image` took any text (W3-CMP-15). These links end up in an `href`.

use platform::form::{CharSpec, INVALID_URL, char_field, http_url_ok};
use serde_json::Value;

/// A field a partial body leaves out (`None`), sends as null (`Some(None)`) or sends.
pub type Sent<T> = Option<Option<T>>;

/// `read` over the body's `key` when the body sends it.
///
/// ```
/// use campus::fields::sent;
/// use platform::form::Body;
/// use serde_json::{Value, json};
/// let body = Body::from_json(json!({"a": 1}).as_object().unwrap().clone());
/// let read = |v: &Value| Ok::<_, String>(v.as_i64());
/// assert_eq!(sent(&body, "a", read), Ok(Some(Some(1))));
/// assert_eq!(sent(&body, "b", read), Ok(None));
/// ```
///
/// # Errors
/// `read`'s error.
pub fn sent<T, E>(
    body: &platform::form::Body,
    key: &str,
    read: impl FnOnce(&Value) -> Result<T, E>,
) -> Result<Option<T>, E> {
    body.get(key).map(read).transpose()
}

/// One `URLField(max_length=max)` value: trimmed, null and blank as allowed, then every validator that
/// fails (the length and the link), in DRF's order.
///
/// ```
/// use campus::fields::url;
/// use serde_json::json;
/// assert_eq!(url(&json!(" https://x.org "), 30, true, true), Ok(Some("https://x.org".into())));
/// assert_eq!(url(&json!(""), 30, true, true), Ok(Some(String::new())));
/// assert_eq!(url(&json!(null), 30, true, true), Ok(None));
/// assert_eq!(url(&json!("ftp://x.org"), 30, false, false), Err(vec!["Enter a valid URL.".to_owned()]));
/// assert_eq!(url(&json!("javascript:alert(1)"), 5, false, false).unwrap_err().len(), 2);
/// ```
///
/// # Errors
/// The field's messages.
pub fn url(v: &Value, max: usize, allow_null: bool, allow_blank: bool) -> Result<Option<String>, Vec<String>> {
    let spec = CharSpec { max_length: None, allow_null, allow_blank, trim: true };
    let Some(text) = char_field(v, &spec).map_err(|e| vec![e])? else { return Ok(None) };
    if text.is_empty() {
        return Ok(Some(text));
    }
    let mut errors = Vec::new();
    if text.chars().count() > max {
        errors.push(format!("Ensure this field has no more than {max} characters."));
    }
    if !http_url_ok(&text) {
        errors.push(INVALID_URL.to_owned());
    }
    if errors.is_empty() { Ok(Some(text)) } else { Err(errors) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_long_link_reports_only_its_length() {
        let long = format!("https://x.org/{}", "a".repeat(20));
        assert_eq!(
            url(&json!(long), 20, false, false),
            Err(vec!["Ensure this field has no more than 20 characters.".into()])
        );
        assert_eq!(url(&json!(long), 40, false, false), Ok(Some(long)));
    }

    #[test]
    fn null_and_blank_follow_the_field() {
        assert_eq!(url(&json!(null), 9, false, false), Err(vec![platform::form::NULL.to_owned()]));
        assert_eq!(url(&json!("  "), 9, false, false), Err(vec![platform::form::BLANK.to_owned()]));
        assert_eq!(url(&json!(true), 9, true, true), Err(vec!["Not a valid string.".to_owned()]));
    }
}
