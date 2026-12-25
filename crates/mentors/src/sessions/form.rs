//! The session fields (Django `SessionCreateSerializer`,
//! `SessionUpdateSerializer`, `StudentSessionRequestSerializer`,
//! serializers.py:1091-1375 and 2146-2300): DRF's field checks in the
//! serializers' order, then the mode rules.

use chrono::NaiveDateTime;
use platform::form::{Body, CharSpec, Errors, NULL, REQUIRED, datetime_field, integer_field};
use platform::py;
use serde_json::Value;

use crate::form::{choice, long_text, text};

/// `Mode`'s values.
pub const MODES: [&str; 3] = ["ONLINE", "OFFLINE", "HYBRID"];
/// The longest description (`enforce_max_length(value, 5000)`).
pub const DESCRIPTION_MAX: usize = 5000;
/// The largest `IntegerField` value.
pub const INT_MAX: i64 = 2_147_483_647;
/// Both ends in one order.
pub const START_BEFORE_END: &str = "Session start time must be before end time.";
/// A start that is not ahead.
pub const START_IN_FUTURE: &str = "Session start time must be in the future.";

/// The fields the forms share; the outer `None` is "not sent".
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Fields {
    /// Title.
    pub title: Option<String>,
    /// Description.
    pub description: Option<Option<String>>,
    /// Mode.
    pub mode: Option<&'static str>,
    /// Start.
    pub starts_at: Option<NaiveDateTime>,
    /// End.
    pub ends_at: Option<NaiveDateTime>,
    /// Meeting link.
    pub meeting_link: Option<Option<String>>,
    /// Venue.
    pub venue: Option<Option<String>>,
    /// Mentee cap, at least 1 (W4-MEN-30).
    pub max_participants: Option<Option<i64>>,
}

/// A value sent and not null, through `read`; `Ok(None)` when missing,
/// `Err` for null.
pub fn present<T>(body: &Body, key: &str, read: impl Fn(&Value) -> Result<T, String>) -> Result<Option<T>, String> {
    match body.get(key) {
        None => Ok(None),
        Some(Value::Null) => Err(NULL.into()),
        Some(v) => read(v).map(Some),
    }
}

/// A datetime: required unless `partial`, never null.
fn when(body: &Body, key: &str, partial: bool) -> Result<Option<NaiveDateTime>, String> {
    match present(body, key, datetime_field)? {
        None if !partial => Err(REQUIRED.into()),
        v => Ok(v),
    }
}

/// An optional nullable text, marking whether it was sent.
#[expect(clippy::option_option, reason = "absent, null or a value")]
fn sent_text(body: &Body, key: &str, max: usize) -> Result<Option<Option<String>>, String> {
    if body.get(key).is_none() {
        return Ok(None);
    }
    text(body, key, max, true).map(Some)
}

/// Records `r` under `key`, keeping the value.
pub fn keep<T>(e: &mut Errors, key: &str, r: Result<T, String>) -> Option<T> {
    r.map_err(|m| e.add(key, m)).ok()
}

/// The shared fields, required ones enforced unless `partial`.
pub fn fields(body: &Body, partial: bool, e: &mut Errors) -> Fields {
    let title = keep(e, "title", read_title(body, partial)).flatten();
    let description = keep(e, "description", sent_long(body)).flatten();
    let mode = keep(e, "mode", present(body, "mode", |v| choice(v, &MODES))).flatten();
    let starts_at = keep(e, "starts_at", when(body, "starts_at", partial)).flatten();
    let ends_at = keep(e, "ends_at", when(body, "ends_at", partial)).flatten();
    let meeting_link = keep(e, "meeting_link", sent_text(body, "meeting_link", 500)).flatten();
    let venue = keep(e, "venue", sent_text(body, "venue", 255)).flatten();
    let max_participants = keep(e, "max_participants", cap(body)).flatten();
    Fields { title, description, mode, starts_at, ends_at, meeting_link, venue, max_participants }
}

fn read_title(body: &Body, partial: bool) -> Result<Option<String>, String> {
    let title = body.char("title", &CharSpec::text(150), !partial)?;
    if let Some(t) = &title {
        crate::form::safe_text(t)?;
    }
    Ok(title)
}

#[expect(clippy::option_option, reason = "absent, null or a value")]
fn sent_long(body: &Body) -> Result<Option<Option<String>>, String> {
    if body.get("description").is_none() {
        return Ok(None);
    }
    long_text(body, "description", DESCRIPTION_MAX).map(Some)
}

#[expect(clippy::option_option, reason = "absent, null or a value")]
fn cap(body: &Body) -> Result<Option<Option<i64>>, String> {
    match body.get("max_participants") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => integer_field(v, Some(1), Some(INT_MAX)).map(|n| Some(Some(n))),
    }
}

/// The mode rules of a create (`validate`): an online session takes no
/// venue, an offline one no link, a hybrid one needs both. Nothing is
/// checked when no mode was sent (Django's default applies later).
///
/// ```
/// use mentors::sessions::form::mode_rules;
/// assert!(mode_rules(Some("ONLINE"), Some(" "), None).is_empty());
/// assert_eq!(mode_rules(Some("ONLINE"), Some("Hall"), None)[0].0, "venue");
/// assert_eq!(mode_rules(Some("OFFLINE"), None, Some("https://x"))[0].0, "meeting_link");
/// assert_eq!(mode_rules(Some("HYBRID"), None, None).len(), 2);
/// assert!(mode_rules(None, Some("Hall"), Some("x")).is_empty());
/// ```
pub fn mode_rules(mode: Option<&str>, venue: Option<&str>, link: Option<&str>) -> Vec<(&'static str, &'static str)> {
    let has = |v: Option<&str>| v.is_some_and(|v| !py::strip(v).is_empty());
    match mode {
        Some("ONLINE") if has(venue) => vec![("venue", "Venue must not be provided for an online session.")],
        Some("OFFLINE") if has(link) => {
            vec![("meeting_link", "Meeting link must not be provided for an offline session.")]
        }
        Some("HYBRID") => {
            let mut out = Vec::new();
            if !has(venue) {
                out.push(("venue", "Venue is required for a hybrid session."));
            }
            if !has(link) {
                out.push(("meeting_link", "Meeting link is required for a hybrid session."));
            }
            out
        }
        _ => Vec::new(),
    }
}

/// The mode rules as DRF's error object, if any failed.
pub fn mode_errors(mode: Option<&str>, venue: Option<&str>, link: Option<&str>) -> Option<Errors> {
    let failed = mode_rules(mode, venue, link);
    if failed.is_empty() {
        return None;
    }
    let mut e = Errors::default();
    for (field, text) in failed {
        e.add(field, text);
    }
    Some(e)
}

/// A `non_field_errors` refusal (a plain `ValidationError` in `validate`).
pub fn general(text: &str) -> platform::envelope::ApiError {
    let mut e = Errors::default();
    e.add("non_field_errors", text);
    e.into_message_error()
}

/// One field's refusal (`ValidationError({field: text})`).
pub fn field(key: &str, text: &str) -> platform::envelope::ApiError {
    let mut e = Errors::default();
    e.add(key, text);
    e.into_message_error()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn create_needs_title_and_times_and_partial_needs_nothing() {
        let body = crate::test_body(json!({}));
        let mut e = Errors::default();
        fields(&body, false, &mut e);
        assert_eq!(e.0.keys().collect::<Vec<_>>(), ["title", "starts_at", "ends_at"]);
        let mut e = Errors::default();
        assert_eq!(fields(&body, true, &mut e), Fields::default());
        assert!(e.is_empty());
    }

    #[test]
    fn values_are_read_with_drf_texts() {
        let body = crate::test_body(json!({
            "title": " Talk ", "description": null, "mode": "online", "starts_at": null,
            "ends_at": "2026-01-05T10:00:00Z", "venue": "", "max_participants": 0,
        }));
        let mut e = Errors::default();
        let f = fields(&body, true, &mut e);
        assert_eq!(f.title.as_deref(), Some("Talk"));
        assert_eq!(f.description, Some(None));
        assert_eq!(f.venue, Some(Some(String::new())));
        assert_eq!(f.meeting_link, None);
        assert_eq!(e.0["mode"], json!(["\"online\" is not a valid choice."]));
        assert_eq!(e.0["starts_at"], json!([NULL]));
        assert_eq!(e.0["max_participants"], json!(["Ensure this value is greater than or equal to 1."]));
        let body = crate::test_body(json!({"max_participants": null, "mode": "HYBRID", "description": "x"}));
        let f = fields(&body, true, &mut Errors::default());
        assert_eq!((f.max_participants, f.mode), (Some(None), Some("HYBRID")));
        assert_eq!(f.description, Some(Some("x".into())));
    }

    #[test]
    fn refusals_take_drf_shapes() {
        assert!(mode_errors(Some("ONLINE"), None, None).is_none());
        assert_eq!(mode_errors(Some("HYBRID"), Some("Hall"), None).unwrap().0.len(), 1);
        let mut e = Errors::default();
        assert_eq!(keep(&mut e, "k", Ok::<_, String>(3)), Some(3));
        assert_eq!(keep::<u8>(&mut e, "k", Err("no".into())), None);
        assert_eq!(e.0["k"], json!(["no"]));
        let _ = (general(START_BEFORE_END), field("venue", "x"));
    }
}
