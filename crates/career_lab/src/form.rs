//! `HiringSerializer`'s writable fields, which `HiringCSVRowSerializer`
//! shares: `posted_date`, `role`, `organization`, `title`, `location`,
//! `lastdate`, `applylink`, `jdlink`, `duration`, `remuneration`,
//! `vacancies` and `extracontent`. A create needs `role`, `organization`
//! and `lastdate`; an edit is partial.
//!
//! The two links take `http(s)` only (W4-CAR-4: Django's URL check also
//! took `ftp`); `vacancies` is a whole number the unsigned column holds.

use chrono::NaiveDate;
use platform::form::{
    Body, CharSpec, Errors, INVALID_URL, NULL, REQUIRED, char_field, date_field, http_url_ok, integer_field,
};
use serde_json::Value;

/// One column value to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    /// Text or null.
    Text(Option<String>),
    /// A date or null.
    Date(Option<NaiveDate>),
    /// A whole number or null.
    Int(Option<i64>),
}

/// The checked columns, in field order.
pub type Columns = Vec<(&'static str, Cell)>;

/// The most `vacancies` (`int unsigned`).
pub const VACANCIES_MAX: i64 = 4_294_967_295;

/// The text fields: `(name, max_length, required)`.
const TEXTS: [(&str, Option<usize>, bool); 7] = [
    ("role", Some(255), true),
    ("organization", Some(255), true),
    ("title", Some(255), false),
    ("location", Some(255), false),
    ("duration", Some(100), false),
    ("remuneration", Some(255), false),
    ("extracontent", None, false),
];

/// What DRF's `get_value` reads for `key`: `None` when skipped; a form's
/// empty value is null for a nullable field.
fn value<'a>(body: &'a Body, key: &str, nullable: bool) -> Option<&'a Value> {
    const NULL_VALUE: &Value = &Value::Null;
    match body.get(key) {
        Some(Value::String(s)) if body.is_form() && s.is_empty() && nullable => Some(NULL_VALUE),
        other => other,
    }
}

/// A text field.
fn text(
    body: &Body,
    (key, max, required): (&'static str, Option<usize>, bool),
    create: bool,
    out: &mut Columns,
    errors: &mut Errors,
) {
    let spec = CharSpec { max_length: max, allow_null: !required, allow_blank: !required, trim: true };
    match value(body, key, !required) {
        None if required && create => errors.add(key, REQUIRED),
        None => {}
        Some(v) => match char_field(v, &spec) {
            Ok(t) => out.push((key, Cell::Text(t))),
            Err(m) => errors.add(key, m),
        },
    }
}

/// A date field.
fn date(body: &Body, key: &'static str, required: bool, create: bool, out: &mut Columns, errors: &mut Errors) {
    match value(body, key, !required) {
        None if required && create => errors.add(key, REQUIRED),
        None => {}
        Some(Value::Null) if required => errors.add(key, NULL),
        Some(v) => match date_field(v) {
            Ok(d) => out.push((key, Cell::Date(d))),
            Err(m) => errors.add(key, m),
        },
    }
}

/// A link: at most 200 characters, `http(s)` only; every failed check is
/// listed, as DRF runs every validator.
fn link(body: &Body, key: &'static str, out: &mut Columns, errors: &mut Errors) {
    let Some(v) = value(body, key, true) else { return };
    let spec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
    match char_field(v, &spec) {
        Err(m) => errors.add(key, m),
        Ok(None) => out.push((key, Cell::Text(None))),
        Ok(Some(t)) if t.is_empty() => out.push((key, Cell::Text(Some(t)))),
        Ok(Some(t)) => {
            let long = t.chars().count() > 200;
            if long {
                errors.add(key, "Ensure this field has no more than 200 characters.");
            }
            if !http_url_ok(&t) {
                errors.add(key, INVALID_URL);
            } else if !long {
                out.push((key, Cell::Text(Some(t))));
            }
        }
    }
}

/// `vacancies`: null, or a whole number from 0 to [`VACANCIES_MAX`].
fn vacancies(body: &Body, out: &mut Columns, errors: &mut Errors) {
    match value(body, "vacancies", true) {
        None => {}
        Some(Value::Null) => out.push(("vacancies", Cell::Int(None))),
        Some(v) => match integer_field(v, Some(0), Some(VACANCIES_MAX)) {
            Ok(n) => out.push(("vacancies", Cell::Int(Some(n)))),
            Err(m) => errors.add("vacancies", m),
        },
    }
}

/// The checked body of a create (`create`) or a partial edit.
///
/// ```
/// use career_lab::form::{Cell, check};
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().cloned().unwrap_or_default());
/// let ok = check(&body(json!({"role": " Dev ", "organization": "Org", "lastdate": "2027-01-31"})), true).unwrap();
/// assert_eq!(ok[0], ("role", Cell::Text(Some("Dev".into()))));
/// let e = check(&body(json!({"applylink": "ftp://x.io"})), true).unwrap_err();
/// assert_eq!(e.0["applylink"][0], "Enter a valid URL.");
/// assert_eq!(e.0["role"][0], "This field is required.");
/// assert!(check(&body(json!({"vacancies": 3})), false).is_ok());
/// ```
///
/// # Errors
/// The field errors.
pub fn check(body: &Body, create: bool) -> Result<Columns, Errors> {
    let mut out = Columns::new();
    let mut errors = Errors::default();
    date(body, "posted_date", false, create, &mut out, &mut errors);
    for field in &TEXTS[..4] {
        text(body, *field, create, &mut out, &mut errors);
    }
    date(body, "lastdate", true, create, &mut out, &mut errors);
    link(body, "applylink", &mut out, &mut errors);
    link(body, "jdlink", &mut out, &mut errors);
    for field in &TEXTS[4..6] {
        text(body, *field, create, &mut out, &mut errors);
    }
    vacancies(body, &mut out, &mut errors);
    text(body, TEXTS[6], create, &mut out, &mut errors);
    if errors.is_empty() { Ok(out) } else { Err(errors) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: Value) -> Body {
        match v {
            Value::Object(m) => Body::from_json(m),
            _ => Body::default(),
        }
    }

    #[test]
    fn columns_follow_the_serializers_field_order() {
        let all = json!({
            "extracontent": "e", "vacancies": "4", "remuneration": "r", "duration": "d", "jdlink": "https://a.io/jd",
            "applylink": "http://a.io", "lastdate": "2027-1-2", "location": "l", "title": "t",
            "organization": "o", "role": "r", "posted_date": null,
        });
        let cols = check(&body(all), true).unwrap_or_default();
        let names: Vec<&str> = cols.iter().map(|(c, _)| *c).collect();
        assert_eq!(
            names,
            [
                "posted_date",
                "role",
                "organization",
                "title",
                "location",
                "lastdate",
                "applylink",
                "jdlink",
                "duration",
                "remuneration",
                "vacancies",
                "extracontent",
            ]
        );
        assert_eq!(cols[0].1, Cell::Date(None));
        assert_eq!(cols[10].1, Cell::Int(Some(4)));
    }

    #[test]
    fn required_fields_refuse_null_and_blank() {
        let e = check(&body(json!({"role": "", "organization": null, "lastdate": null})), true).unwrap_err();
        assert_eq!(e.0["role"][0], "This field may not be blank.");
        assert_eq!(e.0["organization"][0], "This field may not be null.");
        assert_eq!(e.0["lastdate"][0], "This field may not be null.");
        assert!(check(&body(json!({"title": ""})), false).is_ok());
    }

    #[test]
    fn links_list_each_failed_check() {
        let long = format!("ftp://{}", "x".repeat(200));
        let e = check(&body(json!({"jdlink": long})), false).unwrap_err();
        assert_eq!(e.0["jdlink"], json!(["Ensure this field has no more than 200 characters.", "Enter a valid URL."]));
        let e = check(&body(json!({"jdlink": format!("https://a.io/{}", "x".repeat(190))})), false).unwrap_err();
        assert_eq!(e.0["jdlink"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            check(&body(json!({"jdlink": ""})), false).ok(),
            Some(vec![("jdlink", Cell::Text(Some(String::new())))])
        );
        assert_eq!(check(&body(json!({"jdlink": null})), false).ok(), Some(vec![("jdlink", Cell::Text(None))]));
    }

    #[test]
    fn vacancies_are_whole_and_not_negative() {
        let e = check(&body(json!({"vacancies": -1})), false).unwrap_err();
        assert_eq!(e.0["vacancies"][0], "Ensure this value is greater than or equal to 0.");
        let e = check(&body(json!({"vacancies": "x"})), false).unwrap_err();
        assert_eq!(e.0["vacancies"][0], "A valid integer is required.");
        assert!(check(&body(json!({"vacancies": VACANCIES_MAX})), false).is_ok());
        assert!(check(&body(json!({"vacancies": VACANCIES_MAX + 1})), false).is_err());
        assert_eq!(check(&body(json!({"vacancies": null})), false).ok(), Some(vec![("vacancies", Cell::Int(None))]));
    }

    #[test]
    fn dates_take_iso_text() {
        let e = check(&body(json!({"posted_date": "31/01/2027"})), false).unwrap_err();
        assert!(e.0.contains_key("posted_date"));
        let e = check(&body(json!({"lastdate": 5})), false).unwrap_err();
        assert!(e.0.contains_key("lastdate"));
    }
}
