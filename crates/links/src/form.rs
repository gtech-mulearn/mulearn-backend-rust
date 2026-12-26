//! The body of a create or an edit (Django `ShortenUrlsCreateUpdateSerializer`):
//! `title`, `long_url` and `short_url`, checked in that order and every
//! field's error reported at once. Unknown keys are refused, as the
//! project's strict serializers do.
//!
//! `short_url` is required (at most 100 characters). `title` (at most 100)
//! and `long_url` (at most 500) may be left out, but not sent blank
//! (W5-URL-6: Django set no length and failed on long values). A `long_url`
//! that is sent must be an absolute `http` or `https` URL (W5-URL-1). A new
//! or changed `short_url` may hold only letters, digits, `_`, `.`, `/` and
//! `-`, may not start with `/` and may not hold `..` (W5-URL-5); its
//! uniqueness is checked against the table by [`crate::write`].

use platform::form::{Body, CharSpec, Errors, INVALID_URL, http_url_ok};

/// Django's refusal of a `short_url` outside the character rule.
pub const RULE: &str = "Your shortened URL should be less than 300 characters in length,only include letters, numbers \
                        and following special characters (/_)";

/// The `UniqueValidator`'s refusal of a `short_url` another link holds.
pub const TAKEN: &str = "url shortener with this short url already exists.";

/// The body keys a create or an edit reads, in Django's field order.
pub const KEYS: [&str; 3] = ["title", "long_url", "short_url"];

/// `title`: the column's 100 characters.
const TITLE: CharSpec = CharSpec::text(100);

/// `long_url`: the column's 500 characters.
const LONG_URL: CharSpec = CharSpec::text(500);

/// `short_url`: the column's 100 characters.
const SHORT_URL: CharSpec = CharSpec::text(100);

/// A body's fields that passed their own checks; a field left out (or
/// refused) is `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fields {
    /// The link's title.
    pub title: Option<String>,
    /// Where the link points.
    pub long_url: Option<String>,
    /// The path under `mulearn.org/r/`.
    pub short_url: Option<String>,
}

/// Reads `body`: its fields and the errors found so far, or (`Err`) the
/// shape error or the unknown keys, which stop the checks.
///
/// ```
/// use links::form::fields;
/// use platform::form::Body;
/// let body = Body::from_json(serde_json::json!({"title": "", "long_url": "javascript:x"}).as_object().unwrap().clone());
/// let (f, errors) = fields(&body).unwrap();
/// assert_eq!((f.title, f.long_url, f.short_url), (None, None, None));
/// assert_eq!(errors.0["title"][0], "This field may not be blank.");
/// assert_eq!(errors.0["long_url"][0], "Enter a valid URL.");
/// assert_eq!(errors.0["short_url"][0], "This field is required.");
/// ```
///
/// # Errors
/// The body is not an object, or it holds a key outside [`KEYS`].
pub fn fields(body: &Body) -> Result<(Fields, Errors), Errors> {
    if let Some(errors) = body.shape_errors().or_else(|| body.unknown_fields(&KEYS)) {
        return Err(errors);
    }
    let mut errors = Errors::default();
    let mut read = |key: &str, spec: &CharSpec, required: bool| match body.char(key, spec, required) {
        Ok(value) => value,
        Err(e) => {
            errors.add(key, e);
            None
        }
    };
    let title = read("title", &TITLE, false);
    let long_url = read("long_url", &LONG_URL, false);
    let short_url = read("short_url", &SHORT_URL, true);
    let long_url = match long_url {
        Some(url) if !http_url_ok(&url) => {
            errors.add("long_url", INVALID_URL);
            None
        }
        url => url,
    };
    Ok((Fields { title, long_url, short_url }, errors))
}

/// Whether a new or changed `short_url` keeps the character rule.
///
/// ```
/// use links::form::short_url_ok;
/// assert!(short_url_ok("ig-week_2") && short_url_ok("events/2026.12") && short_url_ok("A1"));
/// assert!(!short_url_ok("/home") && !short_url_ok("a/../b") && !short_url_ok("a b"));
/// assert!(!short_url_ok("a?b") && !short_url_ok("café") && !short_url_ok("a+b"));
/// ```
pub fn short_url_ok(value: &str) -> bool {
    !value.starts_with('/')
        && !value.contains("..")
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    fn body(v: &serde_json::Value) -> Body {
        Body::from_json(v.as_object().unwrap().clone())
    }

    #[test]
    fn a_full_body_is_trimmed_and_kept() {
        let (f, errors) =
            fields(&body(&json!({"title": " T ", "long_url": "https://mulearn.org/x", "short_url": " ig "}))).unwrap();
        assert!(errors.is_empty());
        assert_eq!(
            f,
            Fields {
                title: Some("T".into()),
                long_url: Some("https://mulearn.org/x".into()),
                short_url: Some("ig".into())
            }
        );
        let (f, errors) = fields(&body(&json!({"short_url": "ig"}))).unwrap();
        assert!(errors.is_empty() && f.title.is_none() && f.long_url.is_none());
    }

    #[test]
    fn lengths_follow_the_columns_and_errors_keep_field_order() {
        let long = format!("https://mulearn.org/{}", "a".repeat(481));
        let (_, errors) =
            fields(&body(&json!({"short_url": "s".repeat(101), "long_url": long, "title": "t".repeat(101)}))).unwrap();
        let keys: Vec<&String> = errors.0.keys().collect();
        assert_eq!(keys, ["title", "long_url", "short_url"]);
        assert_eq!(errors.0["title"][0], "Ensure this field has no more than 100 characters.");
        assert_eq!(errors.0["long_url"][0], "Ensure this field has no more than 500 characters.");
        assert_eq!(errors.0["short_url"][0], "Ensure this field has no more than 100 characters.");
        let fits = format!("https://mulearn.org/{}", "a".repeat(480));
        assert!(fields(&body(&json!({"short_url": "s", "long_url": fits}))).unwrap().1.is_empty());
    }

    #[test]
    fn only_http_targets_and_known_keys_pass() {
        for bad in ["javascript:alert(1)", "data:text/html,x", "ftp://x.org", "mulearn.org", "https://"] {
            let (f, errors) = fields(&body(&json!({"short_url": "s", "long_url": bad}))).unwrap();
            assert_eq!((f.long_url, errors.0["long_url"][0].as_str()), (None, Some(INVALID_URL)), "{bad}");
        }
        assert!(fields(&body(&json!({"short_url": "s", "count": 5}))).is_err());
        assert!(fields(&body(&json!({"short_url": "s", "long_url": "HTTP://x.org"}))).unwrap().1.is_empty());
    }

    proptest! {
        #[test]
        fn a_kept_short_url_never_climbs_or_starts_at_the_root(s in "[A-Za-z0-9_./ ?-]{1,12}") {
            if short_url_ok(&s) {
                prop_assert!(!s.starts_with('/') && !s.contains("..") && !s.contains(' ') && !s.contains('?'));
            }
        }
    }
}
