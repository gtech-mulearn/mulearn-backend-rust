//! The job posting fields (Django `JobCreateSerializer`,
//! `JobUpdateSerializer` and `JobRuleSerializer`, job_serializers.py:9-130).
//!
//! `job_type`, `duration_unit` and `certificate_provided` are matched to
//! their column's values ignoring case and stored as the column spells them
//! (W4-COM-6: Django stored any text, and an unknown value answered 500).
//! A blank `duration_unit` or `certificate_provided` is null. Karma and
//! level rules must hold an integer and a skill rule an active skill id
//! (W4-COM-7; Django checked skills only).

use platform::form::{Body, CharSpec, Errors, REQUIRED, char_field, datetime_field, integer_field};
use platform::py;
use platform::sql::Arg;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use crate::form::checks;

/// `company_jobs.job_type` values.
pub const JOB_TYPES: [&str; 6] = ["Hybrid", "Full-Time", "Remote", "Part-Time", "Internship", "Gig"];
/// `company_jobs.duration_unit` values.
pub const UNITS: [&str; 3] = ["days", "weeks", "months"];
/// `company_jobs.certificate_provided` values.
pub const CERTIFICATE: [&str; 2] = ["Yes", "No"];
/// `company_jobs.status` values (`JobUpdateSerializer.status`).
pub const STATUSES: [&str; 7] =
    ["Draft", "Pending Approval", "Needs Revision", "Active", "Closed", "Expired", "Rejected"];
/// Rules whose value is a number.
pub const NUMBER_RULES: [&str; 4] = ["min_karma", "max_karma", "min_level", "max_level"];

/// The fields of a create (`id` is read-only: accepted, ignored).
pub const CREATE: [&str; 15] = [
    "id",
    "title",
    "experience",
    "job_description",
    "location",
    "salary_range",
    "job_type",
    "duration_value",
    "duration_unit",
    "hourly_rate",
    "deliverables",
    "stipend",
    "certificate_provided",
    "expires_at",
    "rules",
];
/// The fields of an update.
pub const UPDATE: [&str; 15] = [
    "title",
    "experience",
    "job_description",
    "location",
    "salary_range",
    "job_type",
    "status",
    "duration_value",
    "duration_unit",
    "hourly_rate",
    "deliverables",
    "stipend",
    "certificate_provided",
    "expires_at",
    "rules",
];

/// Clean job fields: column assignments, the rules when sent, the status
/// when sent.
#[derive(Debug, Default, PartialEq)]
pub struct Clean {
    /// `(column = ? term, value)` in field order.
    pub sets: Vec<(&'static str, Arg)>,
    /// `(rule_type, rule_value)` when `rules` was sent.
    pub rules: Option<Vec<(String, String)>>,
    /// `status` when sent (updates only).
    pub status: Option<String>,
    /// Whether a field other than `status` was sent.
    pub content: bool,
}

/// The value of `choices` equal to `v` ignoring case, or DRF's choice error.
///
/// ```
/// use companies::jobs::form::{JOB_TYPES, choice};
/// use serde_json::json;
/// assert_eq!(choice(&json!("full-time"), &JOB_TYPES), Ok("Full-Time"));
/// assert_eq!(choice(&json!("x"), &JOB_TYPES), Err("\"x\" is not a valid choice.".into()));
/// ```
///
/// # Errors
/// The message for a value outside `choices`.
pub fn choice(v: &Value, choices: &[&'static str]) -> Result<&'static str, String> {
    let text = py::to_str(v);
    let trimmed = py::strip(&text);
    choices
        .iter()
        .find(|c| c.eq_ignore_ascii_case(trimmed))
        .copied()
        .ok_or_else(|| format!("\"{text}\" is not a valid choice."))
}

/// A DRF `DecimalField(max_digits=10, decimal_places=2)` value as stored
/// (two decimals).
///
/// ```
/// use companies::jobs::form::decimal;
/// use serde_json::json;
/// assert_eq!(decimal(&json!("12.5")).unwrap(), "12.50");
/// assert_eq!(decimal(&json!(300)).unwrap(), "300.00");
/// assert!(decimal(&json!("1.234")).is_err());
/// assert!(decimal(&json!("123456789")).is_err());
/// assert!(decimal(&json!("x")).is_err());
/// ```
///
/// # Errors
/// DRF's messages.
pub fn decimal(v: &Value) -> Result<String, String> {
    let invalid = || "A valid number is required.".to_owned();
    let text = match v {
        Value::Number(n) => n.to_string(),
        Value::String(s) if s.chars().count() > 1000 => return Err("String value too large.".into()),
        Value::String(s) => py::strip(s).to_owned(),
        _ => return Err(invalid()),
    };
    let (sign, unsigned) = match text.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", text.strip_prefix('+').unwrap_or(&text)),
    };
    let (whole, frac) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if (whole.is_empty() && frac.is_empty()) || !whole.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let digits = format!("{whole}{frac}");
    let significant = digits.trim_start_matches('0').len().max(1);
    let places = frac.len();
    let (total, before) = if significant > places { (significant, significant - places) } else { (places, 0) };
    if total > 10 {
        return Err("Ensure that there are no more than 10 digits in total.".into());
    }
    if places > 2 {
        return Err("Ensure that there are no more than 2 decimal places.".into());
    }
    if before > 8 {
        return Err("Ensure that there are no more than 8 digits before the decimal point.".into());
    }
    let whole = whole.trim_start_matches('0');
    Ok(format!("{sign}{}.{frac:0<2}", if whole.is_empty() { "0" } else { whole }))
}

fn text(e: &mut Errors, sets: &mut Vec<(&'static str, Arg)>, body: &Body, name: &'static str, spec: CharSpec) {
    let Some(v) = body.get(name) else { return };
    match char_field(v, &spec) {
        Ok(t) => sets.push((name, Arg::MaybeStr(t))),
        Err(m) => e.add(name, m),
    }
}

fn enum_field(
    e: &mut Errors,
    sets: &mut Vec<(&'static str, Arg)>,
    body: &Body,
    name: &'static str,
    choices: &[&'static str],
) {
    let Some(v) = body.get(name) else { return };
    match char_field(v, &CharSpec::optional(20)) {
        Ok(None) => sets.push((name, Arg::MaybeStr(None))),
        Ok(Some(t)) if t.is_empty() => sets.push((name, Arg::MaybeStr(None))),
        Ok(Some(_)) => match choice(v, choices) {
            Ok(c) => sets.push((name, Arg::Str(c.to_owned()))),
            Err(m) => e.add(name, m),
        },
        Err(m) => e.add(name, m),
    }
}

/// Reads a create (`creating`) or an update of `body`.
///
/// # Errors
/// A failed query (the skill check).
pub async fn read(conn: &mut MySqlConnection, body: &Body, creating: bool) -> sqlx::Result<Result<Clean, Errors>> {
    let allowed: &[&str] = if creating { &CREATE } else { &UPDATE };
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(allowed)) {
        return Ok(Err(e));
    }
    let mut e = Errors::default();
    let mut c = Clean::default();
    for required in ["title", "job_type"] {
        if creating && body.get(required).is_none() {
            e.add(required, REQUIRED);
        }
    }
    text(&mut e, &mut c.sets, body, "title", CharSpec::text(75));
    text(&mut e, &mut c.sets, body, "experience", CharSpec::optional(20));
    let long = CharSpec { max_length: None, ..CharSpec::optional(0) };
    text(&mut e, &mut c.sets, body, "job_description", long);
    text(&mut e, &mut c.sets, body, "location", CharSpec::optional(75));
    text(&mut e, &mut c.sets, body, "salary_range", CharSpec::optional(36));
    if let Some(v) = body.get("job_type") {
        match char_field(v, &CharSpec::text(20)).and_then(|_| choice(v, &JOB_TYPES)) {
            Ok(t) => c.sets.push(("job_type", Arg::Str(t.to_owned()))),
            Err(m) => e.add("job_type", m),
        }
    }
    if let Some(v) = body.get("status") {
        match v.as_str().filter(|s| STATUSES.contains(s)) {
            Some(s) => c.status = Some(s.to_owned()),
            None => e.add("status", format!("\"{}\" is not a valid choice.", py::to_str(v))),
        }
    }
    let duration = body.get("duration_value").map(|v| match v {
        Value::Null => Ok(None),
        v => integer_field(v, Some(0), Some(32767)).map(Some),
    });
    match &duration {
        Some(Ok(n)) => c.sets.push(("duration_value", n.map_or(Arg::MaybeStr(None), Arg::Int))),
        Some(Err(m)) => e.add("duration_value", m.clone()),
        None => {}
    }
    enum_field(&mut e, &mut c.sets, body, "duration_unit", &UNITS);
    if let Some(v) = body.get("hourly_rate") {
        match v {
            Value::Null => c.sets.push(("hourly_rate", Arg::MaybeStr(None))),
            v => match decimal(v) {
                Ok(d) => c.sets.push(("hourly_rate", Arg::Str(d))),
                Err(m) => e.add("hourly_rate", m),
            },
        }
    }
    if let Some(v) = body.get("deliverables") {
        match checks::json_input(v, body.is_form()).and_then(|j| checks::json_list(checks::ListRule::Any, &j)) {
            Ok(Value::Null) => c.sets.push(("deliverables", Arg::MaybeStr(None))),
            Ok(j) => c.sets.push(("deliverables", Arg::Str(j.to_string()))),
            Err(m) => e.add("deliverables", m),
        }
    }
    text(&mut e, &mut c.sets, body, "stipend", CharSpec::optional(75));
    enum_field(&mut e, &mut c.sets, body, "certificate_provided", &CERTIFICATE);
    if let Some(v) = body.get("expires_at") {
        match v {
            Value::Null => c.sets.push(("expires_at", Arg::MaybeStr(None))),
            v => match datetime_field(v) {
                Ok(t) => c.sets.push(("expires_at", Arg::Time(t))),
                Err(m) => e.add("expires_at", m),
            },
        }
    }
    if let Some(v) = body.get("rules") {
        match rules(conn, v).await? {
            Ok(r) => c.rules = Some(r),
            Err(errors) => e.set("rules", errors),
        }
    }
    if !e.is_empty() {
        return Ok(Err(e));
    }
    if let Some(m) = pair(body) {
        let mut e = Errors::default();
        e.add(m.0, m.1);
        return Ok(Err(e));
    }
    c.content = body.keys().any(|k| k != "status");
    Ok(Ok(c))
}

/// The duration pair check on the sent values.
fn pair(body: &Body) -> Option<(&'static str, &'static str)> {
    let value = body.get("duration_value").filter(|v| !v.is_null());
    let unit = body.get("duration_unit").filter(|v| py::truthy(v));
    match (value, unit) {
        (Some(_), None) => Some(("duration_unit", "duration_unit is required when duration_value is provided.")),
        (None, Some(_)) => Some(("duration_value", "duration_value is required when duration_unit is provided.")),
        _ => None,
    }
}

/// `rules`: a list of `{rule_type, rule_value}`, or DRF's list errors.
async fn rules(conn: &mut MySqlConnection, v: &Value) -> sqlx::Result<Result<Vec<(String, String)>, Value>> {
    let Value::Array(items) = v else {
        let got = py::type_name(v);
        return Ok(Err(json!({"non_field_errors": [format!("Expected a list of items but got type \"{got}\".")]})));
    };
    let mut out = Vec::with_capacity(items.len());
    let mut errors: Vec<Value> = Vec::with_capacity(items.len());
    for item in items {
        let (rule, e) = rule(item);
        if let Some(r) = rule {
            out.push(r);
        }
        errors.push(Value::Object(e));
    }
    let skills: Vec<&str> = out.iter().filter(|(t, _)| t == "skill").map(|(_, v)| v.as_str()).collect();
    let active: Vec<(String,)> =
        platform::sql::fetch_in(&mut *conn, "SELECT id FROM skill WHERE is_active = 1 AND id IN ({ids})", &[], &skills)
            .await?;
    let mut kept = out.iter();
    for e in &mut errors {
        let Value::Object(map) = e else { continue };
        if !map.is_empty() {
            continue;
        }
        let Some((t, v)) = kept.next() else { break };
        if t == "skill" && !active.iter().any(|(a,)| a.eq_ignore_ascii_case(v)) {
            map.insert(
                "rule_value".into(),
                json!(["rule_value must be an active Skill id when rule_type is 'skill'."]),
            );
        }
    }
    if errors.iter().all(|e| e.as_object().is_some_and(Map::is_empty)) {
        Ok(Ok(out))
    } else {
        Ok(Err(Value::Array(errors)))
    }
}

/// One rule, and its errors (none when the rule is kept).
fn rule(item: &Value) -> (Option<(String, String)>, Map<String, Value>) {
    let mut e = Map::new();
    let Value::Object(map) = item else {
        let got = py::type_name(item);
        e.insert("non_field_errors".into(), json!([format!("Invalid data. Expected a dictionary, but got {got}.")]));
        return (None, e);
    };
    for key in map.keys().filter(|k| !["id", "rule_type", "rule_value"].contains(&k.as_str())) {
        e.insert(key.clone(), json!(["Unknown field."]));
    }
    let mut field = |name: &str, max: usize| match map.get(name) {
        None => {
            e.insert(name.into(), json!([REQUIRED]));
            None
        }
        Some(v) => match char_field(v, &CharSpec::text(max)) {
            Ok(t) => t,
            Err(m) => {
                e.insert(name.into(), json!([m]));
                None
            }
        },
    };
    let (kind, value) = (field("rule_type", 50), field("rule_value", 150));
    if let (Some(k), Some(v)) = (&kind, &value)
        && NUMBER_RULES.contains(&k.as_str())
        && py::int(v).is_none()
    {
        e.insert("rule_value".into(), json!([format!("rule_value must be an integer when rule_type is '{k}'.")]));
    }
    match (kind, value) {
        (Some(k), Some(v)) if e.is_empty() => (Some((k, v)), e),
        _ => (None, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_body as body;

    #[test]
    fn rules_report_per_item() {
        let (r, e) = rule(&json!({"rule_type": "min_karma", "rule_value": "ten"}));
        assert_eq!(r, None);
        assert_eq!(e["rule_value"], json!(["rule_value must be an integer when rule_type is 'min_karma'."]));
        let (r, e) = rule(&json!({"rule_type": "degree", "rule_value": " B.Tech ", "id": "x"}));
        assert_eq!((r, e.is_empty()), (Some(("degree".into(), "B.Tech".into())), true));
        let (_, e) = rule(&json!("x"));
        assert_eq!(e["non_field_errors"], json!(["Invalid data. Expected a dictionary, but got str."]));
        let (_, e) = rule(&json!({"rule_value": "1", "x": 1}));
        assert_eq!((e["rule_type"].clone(), e["x"].clone()), (json!([REQUIRED]), json!(["Unknown field."])));
    }

    #[test]
    fn the_duration_pair_is_checked_on_sent_values() {
        assert_eq!(pair(&body(json!({"duration_value": 3}))).map(|p| p.0), Some("duration_unit"));
        assert_eq!(pair(&body(json!({"duration_unit": "days"}))).map(|p| p.0), Some("duration_value"));
        assert_eq!(pair(&body(json!({"duration_value": 3, "duration_unit": "Days"}))), None);
        assert_eq!(pair(&body(json!({"duration_value": null, "duration_unit": ""}))), None);
    }

    #[test]
    fn decimals_count_digits_as_drf() {
        assert_eq!(decimal(&json!("0.5")).unwrap(), "0.50");
        assert_eq!(decimal(&json!("-3")).unwrap(), "-3.00");
        assert_eq!(decimal(&json!("12345678.99")).unwrap(), "12345678.99");
        assert_eq!(
            decimal(&json!("1234567890.9")).unwrap_err(),
            "Ensure that there are no more than 10 digits in total."
        );
        assert_eq!(
            decimal(&json!("123456789")).unwrap_err(),
            "Ensure that there are no more than 8 digits before the decimal point."
        );
        assert!(decimal(&json!(".")).is_err() && decimal(&json!(true)).is_err());
    }
}
