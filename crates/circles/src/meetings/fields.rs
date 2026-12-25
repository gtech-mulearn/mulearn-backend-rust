//! The meeting body's fields (`CircleMeetingLogCreateEditSerializer`,
//! ser:257-434), each checked as DRF checks it, in the serializer's order,
//! with its messages; [`super::plan`] then checks them together.
//!
//! What changed (W4-LC-3, W4-LC-20): `meet_link` is at most 100 characters
//! and an `http(s)` URL, `meet_place` at most 255 (the columns' widths), the
//! coordinates finite and within a `FLOAT`, and `duration` 1 to 24 hours.

use chrono::NaiveDateTime;
use platform::form::{
    Body, CharSpec, Errors, INVALID_URL, NULL, REQUIRED, boolean_field, datetime_field, http_url_ok, integer_field,
};
use platform::py;
use serde_json::Value;

/// The platforms of an online meeting.
pub const PLATFORMS: [&str; 5] = ["Zoom", "Google Meet", "Microsoft Teams", "Discord", "Other"];
/// The modes.
pub const MODES: [&str; 2] = ["online", "offline"];
/// A start that is not in the future.
pub const PAST: &str = "Meeting time must be in the future.";
/// The longest meeting, in hours.
pub const MAX_HOURS: i64 = 24;

/// The fields a body sent: `None` when absent; `Some(None)` when sent as
/// null on a field that allows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sent {
    /// `title`.
    pub title: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// `mode`.
    pub mode: Option<String>,
    /// `platform` (not stored: it becomes the place of an online meeting).
    pub platform: Option<Option<String>>,
    /// `meet_link`.
    pub meet_link: Option<Option<String>>,
    /// `meet_place`.
    pub meet_place: Option<Option<String>>,
    /// `coord_x`.
    pub coord_x: Option<Option<f64>>,
    /// `coord_y`.
    pub coord_y: Option<Option<f64>>,
    /// `meet_time`, UTC.
    pub meet_time: Option<NaiveDateTime>,
    /// `duration`, hours.
    pub duration: Option<i32>,
    /// `is_recurring`.
    pub is_recurring: Option<bool>,
    /// `recurrence_type`.
    pub recurrence_type: Option<Option<String>>,
    /// `recurrence`.
    pub recurrence: Option<Option<i32>>,
    /// `is_report_needed`.
    pub is_report_needed: Option<bool>,
    /// `report_description`.
    pub report_description: Option<Option<String>>,
}

const fn nullable(max: usize) -> CharSpec {
    CharSpec { max_length: Some(max), allow_null: true, allow_blank: false, trim: true }
}

/// A form's empty value of a field that allows null is null (DRF's
/// `get_value` for HTML input).
fn value<'a>(body: &'a Body, key: &str) -> Option<&'a Value> {
    match body.get(key) {
        Some(Value::String(s)) if body.is_form() && s.is_empty() => Some(&Value::Null),
        other => other,
    }
}

/// A `ChoiceField` value: its text when it is one of `choices`.
///
/// ```
/// use circles::meetings::fields::choice;
/// use serde_json::json;
/// assert_eq!(choice(&json!("online"), &["online"]), Ok("online".into()));
/// assert_eq!(choice(&json!("x"), &["online"]).unwrap_err(), "\"x\" is not a valid choice.");
/// assert_eq!(choice(&json!(true), &["online"]).unwrap_err(), "\"True\" is not a valid choice.");
/// ```
///
/// # Errors
/// DRF's message.
pub fn choice(v: &Value, choices: &[&str]) -> Result<String, String> {
    let text = py::to_str(v);
    if choices.contains(&text.as_str()) { Ok(text) } else { Err(format!("\"{text}\" is not a valid choice.")) }
}

/// A nullable `FloatField` value, finite and within a `FLOAT`.
///
/// ```
/// use circles::meetings::fields::float;
/// use serde_json::json;
/// assert_eq!(float(&json!(10.5)), Ok(Some(10.5)));
/// assert_eq!(float(&json!(" 7 ")), Ok(Some(7.0)));
/// assert_eq!(float(&json!(true)), Ok(Some(1.0)));
/// assert_eq!(float(&json!(null)), Ok(None));
/// assert!(float(&json!("nan")).is_err());
/// assert!(float(&json!(1e300)).is_err());
/// assert!(float(&json!("x")).is_err());
/// ```
///
/// # Errors
/// DRF's message.
pub fn float(v: &Value) -> Result<Option<f64>, String> {
    let invalid = || "A valid number is required.".to_owned();
    let n = match v {
        Value::Null => return Ok(None),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().ok_or_else(invalid)?,
        Value::String(s) if s.chars().count() > 1000 => return Err("String value too large.".to_owned()),
        Value::String(s) => py::strip(s).parse::<f64>().map_err(|_| invalid())?,
        _ => return Err(invalid()),
    };
    if n.is_finite() && n.abs() <= f64::from(f32::MAX) { Ok(Some(n)) } else { Err(invalid()) }
}

/// Reads every field of `body`; `required` on a create. A sent
/// `meet_time` must be after `now`.
///
/// # Errors
/// The field errors.
pub fn read(body: &Body, required: bool, now: NaiveDateTime) -> Result<Sent, Errors> {
    if let Some(e) = body.shape_errors() {
        return Err(e);
    }
    let mut e = Errors::default();
    let mut s = Sent::default();
    let need = |e: &mut Errors, key: &str| {
        if required {
            e.add(key, REQUIRED);
        }
    };
    let text = |e: &mut Errors, key: &str, spec: CharSpec| match body.char(key, &spec, required) {
        Ok(v) => v,
        Err(m) => {
            e.add(key, m);
            None
        }
    };
    s.title = text(&mut e, "title", CharSpec::text(100));
    s.description = text(&mut e, "description", CharSpec::text(1000));
    match body.get("mode") {
        None => need(&mut e, "mode"),
        Some(Value::Null) => e.add("mode", NULL),
        Some(v) => match choice(v, &MODES) {
            Ok(m) => s.mode = Some(m),
            Err(m) => e.add("mode", m),
        },
    }
    match value(body, "platform") {
        None => {}
        Some(Value::Null) => s.platform = Some(None),
        Some(v) => match choice(v, &PLATFORMS) {
            Ok(p) => s.platform = Some(Some(p)),
            Err(m) => e.add("platform", m),
        },
    }
    if body.get("meet_link").is_some() {
        match body.char("meet_link", &nullable(100), false) {
            Ok(Some(link)) if !http_url_ok(&link) => e.add("meet_link", INVALID_URL),
            Ok(link) => s.meet_link = Some(link),
            Err(m) => e.add("meet_link", m),
        }
    }
    if body.get("meet_place").is_some() {
        match body.char("meet_place", &nullable(255), false) {
            Ok(place) => s.meet_place = Some(place),
            Err(m) => e.add("meet_place", m),
        }
    }
    for (key, slot) in [("coord_x", &mut s.coord_x), ("coord_y", &mut s.coord_y)] {
        if let Some(v) = value(body, key) {
            match float(v) {
                Ok(n) => *slot = Some(n),
                Err(m) => e.add(key, m),
            }
        }
    }
    match body.get("meet_time") {
        None => need(&mut e, "meet_time"),
        Some(Value::Null) => e.add("meet_time", NULL),
        Some(v) => match datetime_field(v) {
            Ok(t) if t <= now => e.add("meet_time", PAST),
            Ok(t) => s.meet_time = Some(t),
            Err(m) => e.add("meet_time", m),
        },
    }
    match body.get("duration") {
        None => need(&mut e, "duration"),
        Some(Value::Null) => e.add("duration", NULL),
        Some(v) => match integer_field(v, Some(1), Some(MAX_HOURS)) {
            Ok(h) => s.duration = i32::try_from(h).ok(),
            Err(m) => e.add("duration", m),
        },
    }
    s.is_recurring = flag(body, &mut e, "is_recurring");
    if body.get("recurrence_type").is_some() {
        match body.char("recurrence_type", &CharSpec::optional(10), false) {
            Ok(t) => s.recurrence_type = Some(t),
            Err(m) => e.add("recurrence_type", m),
        }
    }
    match value(body, "recurrence") {
        None => {}
        Some(Value::Null) => s.recurrence = Some(None),
        Some(v) => match integer_field(v, Some(i64::from(i32::MIN)), Some(i64::from(i32::MAX))) {
            Ok(n) => s.recurrence = Some(i32::try_from(n).ok()),
            Err(m) => e.add("recurrence", m),
        },
    }
    s.is_report_needed = flag(body, &mut e, "is_report_needed");
    if body.get("report_description").is_some() {
        match body.char("report_description", &CharSpec::optional(1000), false) {
            Ok(t) => s.report_description = Some(t),
            Err(m) => e.add("report_description", m),
        }
    }
    if e.is_empty() { Ok(s) } else { Err(e) }
}

/// An optional, non-null `BooleanField`.
fn flag(body: &Body, e: &mut Errors, key: &str) -> Option<bool> {
    match body.get(key).map(|v| boolean_field(v, false)) {
        Some(Ok(b)) => b,
        Some(Err(m)) => {
            e.add(key, m);
            None
        }
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: &Value) -> Body {
        Body::from_json(v.as_object().unwrap().clone())
    }

    fn now() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 25).and_then(|d| d.and_hms_opt(10, 0, 0)).unwrap()
    }

    #[test]
    fn a_create_names_every_missing_field_in_the_serializers_order() {
        let e = read(&body(&json!({})), true, now()).unwrap_err();
        let keys: Vec<&str> = e.0.keys().map(String::as_str).collect();
        assert_eq!(keys, ["title", "description", "mode", "meet_time", "duration"]);
        assert!(read(&body(&json!({})), false, now()).is_ok());
    }

    #[test]
    fn fields_are_checked_against_the_columns_and_the_bounds() {
        let long = "x".repeat(101);
        let sent = json!({
            "mode": "hybrid", "platform": "Skype", "meet_link": format!("https://{long}"), "meet_place": "",
            "coord_x": "north", "meet_time": "2026-12-25T10:00:00Z", "duration": 25, "recurrence": "x",
            "is_recurring": "maybe",
        });
        let e = read(&body(&sent), false, now()).unwrap_err();
        assert_eq!(e.0["mode"], json!(["\"hybrid\" is not a valid choice."]));
        assert_eq!(e.0["platform"], json!(["\"Skype\" is not a valid choice."]));
        assert_eq!(e.0["meet_link"], json!(["Ensure this field has no more than 100 characters."]));
        assert_eq!(e.0["meet_place"], json!(["This field may not be blank."]));
        assert_eq!(e.0["coord_x"], json!(["A valid number is required."]));
        assert_eq!(e.0["meet_time"], json!([PAST]));
        assert_eq!(e.0["duration"], json!(["Ensure this value is less than or equal to 24."]));
        assert_eq!(e.0["recurrence"], json!(["A valid integer is required."]));
        assert_eq!(e.0["is_recurring"], json!(["Must be a valid boolean."]));
        let e = read(&body(&json!({"meet_link": "javascript:alert(1)", "duration": 0})), false, now()).unwrap_err();
        assert_eq!(e.0["meet_link"], json!([INVALID_URL]));
        assert_eq!(e.0["duration"], json!(["Ensure this value is greater than or equal to 1."]));
    }

    #[test]
    fn sent_values_and_nulls_are_kept_apart_from_missing_ones() {
        let sent = json!({
            "title": " T ", "mode": "offline", "platform": null, "meet_place": "Hall", "coord_x": 10.5, "coord_y": "7",
            "meet_time": "2026-12-26T10:00:00+05:30", "duration": "24", "recurrence_type": null, "recurrence": 3,
            "is_report_needed": false,
        });
        let s = read(&body(&sent), false, now()).unwrap();
        assert_eq!(s.title.as_deref(), Some("T"));
        assert_eq!(s.platform, Some(None));
        assert_eq!(s.meet_link, None);
        assert_eq!((s.coord_x, s.coord_y), (Some(Some(10.5)), Some(Some(7.0))));
        assert_eq!(s.meet_time.unwrap().to_string(), "2026-12-26 04:30:00");
        assert_eq!(s.duration, Some(24));
        assert_eq!((s.recurrence_type, s.recurrence), (Some(None), Some(Some(3))));
        assert_eq!((s.is_recurring, s.is_report_needed), (None, Some(false)));
    }
}
