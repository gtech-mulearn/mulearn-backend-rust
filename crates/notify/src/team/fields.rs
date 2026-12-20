//! The announcement form fields (Django's
//! `BroadcastNotificationWriteSerializer`, a `ModelSerializer` over
//! `title`, `description`, `url` and `expires_at`), with the link rule
//! added (W2-NTF-24).

use chrono::NaiveDateTime;
use platform::form::{Body, CharSpec, Errors, NULL, REQUIRED, datetime_field};

use crate::links::{LINK_REFUSED, link_ok};

/// `title`: `CharField(max_length=100)`.
pub const TITLE: CharSpec = CharSpec::text(100);
/// `description`: `CharField(max_length=300)`.
pub const DESCRIPTION: CharSpec = CharSpec::text(300);
/// The link: the `url` column is `VARCHAR(100)`, `null=True, blank=True`.
pub const URL: CharSpec = CharSpec::optional(100);

/// The fields a request gave, validated; `None` for one it left out.
#[derive(Debug, Default)]
pub struct Content {
    /// Headline.
    pub title: Option<String>,
    /// Body.
    pub description: Option<String>,
    /// Whether `url` was given (a partial update leaves it alone if not).
    pub url_given: bool,
    /// Link; `None` is no link.
    pub url: Option<String>,
    /// Expiry, naive UTC.
    pub expires_at: Option<NaiveDateTime>,
}

/// A link field's clean value, checked against [`link_ok`]; blank and null
/// pass. A refused value is recorded in `errors` and reads as `None`.
pub fn link(errors: &mut Errors, field: &str, value: Result<Option<String>, String>) -> Option<String> {
    match value {
        Ok(Some(link)) if !link.is_empty() && !link_ok(&link) => {
            errors.add(field, LINK_REFUSED);
            None
        }
        Ok(v) => v,
        Err(e) => {
            errors.add(field, e);
            None
        }
    }
}

/// Validates `body`; with `partial`, a missing field is left alone
/// (`partial=True`), else `title`, `description` and `expires_at` are
/// required. Errors come in the serializer's field order.
pub fn content(body: &Body, partial: bool) -> Result<Content, Errors> {
    let mut errors = Errors::default();
    let mut text = |key: &str, spec: &CharSpec| match body.char(key, spec, !partial) {
        Ok(v) => v,
        Err(e) => {
            errors.add(key, e);
            None
        }
    };
    let title = text("title", &TITLE);
    let description = text("description", &DESCRIPTION);
    let url_given = body.get("url").is_some();
    let url = link(&mut errors, "url", body.char("url", &URL, false));
    let expires_at = match body.get("expires_at") {
        None if partial => None,
        None => {
            errors.add("expires_at", REQUIRED);
            None
        }
        Some(v) if v.is_null() => {
            errors.add("expires_at", NULL);
            None
        }
        Some(v) => datetime_field(v).map_err(|e| errors.add("expires_at", e)).ok(),
    };
    if errors.is_empty() { Ok(Content { title, description, url_given, url, expires_at }) } else { Err(errors) }
}
