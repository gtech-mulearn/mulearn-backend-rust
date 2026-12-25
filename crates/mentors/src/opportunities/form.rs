//! The opportunity forms (`IgOpportunityCreateSerializer`,
//! `IgOpportunityUpdateSerializer`): DRF's field checks in the serializers'
//! order. `application_url` is an `http(s)` link and the start comes before
//! the end (W4-MEN-23).

use chrono::NaiveDateTime;
use platform::form::{Body, CharSpec, Errors, INVALID_URL, NULL, REQUIRED, datetime_field, http_url_ok};
use serde_json::Value;

use crate::form::{choice, long_text, safe_text, text};
use crate::sessions::form::keep;

/// The keys of `IgOpportunityCreateSerializer` (`id` is read-only).
pub const CREATE_KEYS: &[&str] =
    &["id", "ig", "org", "type", "title", "description", "eligibility", "application_url", "starts_at", "ends_at"];
/// The keys of `IgOpportunityUpdateSerializer`.
pub const UPDATE_KEYS: &[&str] = &["title", "description", "eligibility", "application_url", "starts_at", "ends_at"];
/// `OpportunityType`.
pub const TYPES: [&str; 4] = ["CHALLENGE", "INTERNSHIP", "HACKATHON", "JOB"];
/// Create with neither a group nor an organisation.
pub const NO_TARGET: &str = "Either ig or org must be set.";
/// An end not after the start (W4-MEN-23).
pub const START_BEFORE_END: &str = "Opportunity start time must be before end time.";
const DESCRIPTION_MAX: usize = 5000;
const ELIGIBILITY_MAX: usize = 3000;

/// The text fields both forms share; the outer `None` is "not sent".
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Fields {
    /// Title.
    pub title: Option<String>,
    /// Description.
    pub description: Option<String>,
    /// Who may apply.
    pub eligibility: Option<Option<String>>,
    /// Where to apply.
    pub application_url: Option<Option<String>>,
    /// Opens.
    pub starts_at: Option<Option<NaiveDateTime>>,
    /// Closes.
    pub ends_at: Option<Option<NaiveDateTime>>,
}

fn sent<T>(body: &Body, key: &str, read: impl Fn() -> Result<T, String>) -> Result<Option<T>, String> {
    if body.get(key).is_none() { Ok(None) } else { read().map(Some) }
}

fn title(body: &Body, partial: bool) -> Result<Option<String>, String> {
    let v = body.char("title", &CharSpec::text(150), !partial)?;
    if let Some(t) = &v {
        safe_text(t)?;
    }
    Ok(v)
}

fn description(body: &Body, partial: bool) -> Result<Option<String>, String> {
    let spec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
    let v = body.char("description", &spec, !partial)?;
    if let Some(d) = v.as_deref() {
        safe_text(d)?;
        if d.chars().count() > DESCRIPTION_MAX {
            return Err(format!("Value exceeds maximum allowed length of {DESCRIPTION_MAX} characters."));
        }
    }
    Ok(v)
}

/// `application_url`: text up to 500, then an `http(s)` link (W4-MEN-23).
fn link(body: &Body) -> Result<Option<String>, String> {
    let v = text(body, "application_url", 500, true)?;
    if v.as_deref().is_some_and(|u| !u.is_empty() && !http_url_ok(u)) {
        return Err(INVALID_URL.into());
    }
    Ok(v)
}

fn when(body: &Body, key: &str) -> Result<Option<NaiveDateTime>, String> {
    match body.get(key) {
        Some(Value::Null) | None => Ok(None),
        Some(v) => datetime_field(v).map(Some),
    }
}

/// The shared fields in the serializers' order, required ones enforced
/// unless `partial`.
pub fn fields(body: &Body, partial: bool, e: &mut Errors) -> Fields {
    Fields {
        title: keep(e, "title", title(body, partial)).flatten(),
        description: keep(e, "description", description(body, partial)).flatten(),
        eligibility: keep(
            e,
            "eligibility",
            sent(body, "eligibility", || long_text(body, "eligibility", ELIGIBILITY_MAX)),
        )
        .flatten(),
        application_url: keep(e, "application_url", sent(body, "application_url", || link(body))).flatten(),
        starts_at: keep(e, "starts_at", sent(body, "starts_at", || when(body, "starts_at"))).flatten(),
        ends_at: keep(e, "ends_at", sent(body, "ends_at", || when(body, "ends_at"))).flatten(),
    }
}

/// The start-before-end rule on the values the row will hold.
///
/// ```
/// use chrono::NaiveDate;
/// use mentors::opportunities::form::in_order;
/// let t = |h| NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(h, 0, 0).unwrap();
/// assert!(in_order(Some(t(1)), Some(t(2))));
/// assert!(!in_order(Some(t(2)), Some(t(2))));
/// assert!(in_order(None, Some(t(1))));
/// ```
pub fn in_order(start: Option<NaiveDateTime>, end: Option<NaiveDateTime>) -> bool {
    !matches!((start, end), (Some(s), Some(e)) if s >= e)
}

/// The required `type` choice.
///
/// # Errors
/// DRF's required, null or choice message.
pub fn kind(body: &Body) -> Result<&'static str, String> {
    match body.get("type") {
        None => Err(REQUIRED.into()),
        Some(Value::Null) => Err(NULL.into()),
        Some(v) => choice(v, &TYPES),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::test_body;

    #[test]
    fn a_create_body_needs_title_description_and_checks_the_link() {
        let mut e = Errors::default();
        let f = fields(&test_body(json!({"application_url": "ftp://mulearn.org", "eligibility": null})), false, &mut e);
        assert_eq!(f.eligibility, Some(None));
        let v = Value::Object(e.0);
        assert_eq!(v["title"], json!([REQUIRED]));
        assert_eq!(v["description"], json!([REQUIRED]));
        assert_eq!(v["application_url"], json!([INVALID_URL]));
    }

    #[test]
    fn a_partial_body_reads_only_what_was_sent() {
        let mut e = Errors::default();
        let f = fields(&test_body(json!({"ends_at": null, "application_url": "https://mulearn.org"})), true, &mut e);
        assert!(e.is_empty());
        assert_eq!(f.title, None);
        assert_eq!(f.ends_at, Some(None));
        assert_eq!(f.starts_at, None);
        assert_eq!(f.application_url, Some(Some("https://mulearn.org".into())));
    }

    #[test]
    fn the_type_is_required_and_a_choice() {
        assert_eq!(kind(&test_body(json!({}))), Err(REQUIRED.into()));
        assert_eq!(kind(&test_body(json!({"type": null}))), Err(NULL.into()));
        assert_eq!(kind(&test_body(json!({"type": "JOB"}))), Ok("JOB"));
        assert!(kind(&test_body(json!({"type": "job"}))).is_err());
    }

    #[test]
    fn a_long_description_is_refused() {
        let long = "x".repeat(DESCRIPTION_MAX + 1);
        assert!(description(&test_body(json!({"description": long})), false).is_err());
        assert_eq!(description(&test_body(json!({"description": " d "})), false), Ok(Some("d".into())));
    }
}
