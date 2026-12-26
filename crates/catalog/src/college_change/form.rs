//! `CollegeChangeSerializer.is_valid()`: the college, the department and the
//! graduation year, read with DRF's rules and looked up, each field's errors
//! under its key in declared order.

use platform::envelope::ApiResult;
use platform::form::{Body, CharSpec, Errors};
use serde_json::Value;
use sqlx::MySqlPool;

use crate::lists::Titled;

/// One looked-up field: read with DRF's rules, then found by id, or the
/// field's error recorded.
struct Lookup {
    key: &'static str,
    spec: CharSpec,
    required: bool,
    sql: &'static str,
    invalid: &'static str,
}

const COLLEGE: Lookup = Lookup {
    key: "org_id",
    spec: CharSpec::text(36),
    required: true,
    sql: "SELECT id, title FROM organization WHERE id = ? AND org_type = 'College' LIMIT 1",
    invalid: "Invalid organization ID provided",
};

const DEPARTMENT: Lookup = Lookup {
    key: "department_id",
    spec: CharSpec { allow_null: true, allow_blank: false, ..CharSpec::text(36) },
    required: false,
    sql: "SELECT id, title FROM department WHERE id = ? LIMIT 1",
    invalid: "Invalid department ID provided",
};

impl Lookup {
    async fn read(&self, pool: &MySqlPool, body: &Body, errors: &mut Errors) -> ApiResult<Option<Titled>> {
        let id = match body.char(self.key, &self.spec, self.required) {
            Ok(Some(id)) => id,
            Ok(None) => return Ok(None),
            Err(message) => {
                errors.add(self.key, message);
                return Ok(None);
            }
        };
        let found = sqlx::query_as::<_, Titled>(self.sql).bind(&id).fetch_optional(pool).await?;
        if found.is_none() {
            errors.add(self.key, self.invalid);
        }
        Ok(found)
    }
}

/// The graduation year's key.
const YEAR: &str = "graduation_year";

/// DRF's `RegexField` is a `CharField`: trimmed, never null or blank, no
/// length limit.
const YEAR_SPEC: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// The `RegexValidator`'s message.
pub const YEAR_PATTERN: &str = "This value does not match the required pattern.";

/// `validate_graduation_year`'s message.
pub const YEAR_RANGE: &str = "Graduation year must be between 2000 and 2040.";

/// A trimmed graduation year as Django PR #3494 takes it: four ASCII digits
/// (`^[0-9]{4}\Z`), then a year from 2000 through 2040.
///
/// ```
/// use catalog::college_change::{YEAR_PATTERN, YEAR_RANGE, check_year};
/// assert_eq!(check_year("2000"), Ok(()));
/// assert_eq!(check_year("2040"), Ok(()));
/// assert_eq!(check_year("1999"), Err(YEAR_RANGE));
/// assert_eq!(check_year("2041"), Err(YEAR_RANGE));
/// assert_eq!(check_year("02024"), Err(YEAR_PATTERN));
/// assert_eq!(check_year("2024.5"), Err(YEAR_PATTERN));
/// assert_eq!(check_year("२०२४"), Err(YEAR_PATTERN));
/// ```
///
/// # Errors
/// [`YEAR_PATTERN`] or [`YEAR_RANGE`].
pub fn check_year(year: &str) -> Result<(), &'static str> {
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return Err(YEAR_PATTERN);
    }
    match year.parse::<u16>() {
        Ok(y) if (2000..=2040).contains(&y) => Ok(()),
        _ => Err(YEAR_RANGE),
    }
}

/// The graduation year, if sent and valid; else its errors are recorded.
/// DRF runs every validator of the field, so a null character also fails
/// the pattern. A value that is not text or a number (a boolean, a list, an
/// object) gets the pattern message too: `RegexField` replaces `CharField`'s
/// `invalid` message with its own (DRF 3.14 `fields.py`, `RegexField`).
fn read_year(body: &Body, errors: &mut Errors) -> Option<String> {
    match body.char(YEAR, &YEAR_SPEC, false) {
        Ok(None) => None,
        Ok(Some(year)) => match check_year(&year) {
            Ok(()) => Some(year),
            Err(message) => {
                errors.add(YEAR, message);
                None
            }
        },
        Err(message) => {
            let sent = body.get(YEAR);
            if sent.is_some_and(|v| v.is_boolean() || v.is_array() || v.is_object()) {
                errors.add(YEAR, YEAR_PATTERN);
                return None;
            }
            errors.add(YEAR, message);
            if sent.and_then(Value::as_str).is_some_and(|s| s.contains('\0')) {
                errors.add(YEAR, YEAR_PATTERN);
            }
            None
        }
    }
}

/// A validated request.
pub(super) struct Change {
    /// The college to move to.
    pub(super) college: Titled,
    /// The department, when one was sent.
    pub(super) department: Option<Titled>,
    /// The graduation year, when one was sent.
    pub(super) graduation_year: Option<String>,
}

/// Field rules, then the lookups, with DRF's messages, keyed by field in
/// declared order.
pub(super) async fn validate(pool: &MySqlPool, body: &Body) -> ApiResult<Change> {
    if let Some(errors) = body.shape_errors() {
        return Err(errors.into_message_error());
    }
    let mut errors = Errors::default();
    let college = COLLEGE.read(pool, body, &mut errors).await?;
    let department = DEPARTMENT.read(pool, body, &mut errors).await?;
    let graduation_year = read_year(body, &mut errors);
    match college {
        Some(college) if errors.is_empty() => Ok(Change { college, department, graduation_year }),
        _ => Err(errors.into_message_error()),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue, header};
    use platform::form::{BLANK, Body, Errors, NULL};
    use serde_json::{Value, json};

    use super::{YEAR_PATTERN, YEAR_RANGE, read_year};

    /// The year read from JSON body `body`, and the field's messages.
    fn read_body(body: &Value) -> (Option<String>, Value) {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let body = Body::parse(&headers, body.to_string().as_bytes()).unwrap();
        let mut errors = Errors::default();
        let year = read_year(&body, &mut errors);
        (year, errors.0.get("graduation_year").cloned().unwrap_or(Value::Null))
    }

    fn read(value: &Value) -> (Option<String>, Value) {
        read_body(&json!({"graduation_year": value}))
    }

    #[test]
    fn the_year_reads_like_drfs_regex_field() {
        assert_eq!(read(&json!(2000)), (Some("2000".into()), Value::Null), "a number is read as text");
        assert_eq!(read(&json!(" 2040 ")), (Some("2040".into()), Value::Null), "trimmed");
        assert_eq!(read(&json!(1999)).1, json!([YEAR_RANGE]));
        for wrong in [json!("20XX"), json!("02024"), json!(2024.5), json!(2024.0)] {
            assert_eq!(read(&wrong).1, json!([YEAR_PATTERN]), "{wrong}");
        }
        assert_eq!(read(&json!("")).1, json!([BLANK]));
        assert_eq!(read(&Value::Null).1, json!([NULL]));
        for not_text in [json!(true), json!(false), json!([2024]), json!({"y": 2024})] {
            assert_eq!(read(&not_text).1, json!([YEAR_PATTERN]), "RegexField's own message: {not_text}");
        }
        assert_eq!(read(&json!("20\u{0}4")).1, json!(["Null characters are not allowed.", YEAR_PATTERN]));
        assert_eq!(read_body(&json!({})), (None, Value::Null), "not sent: no change");
    }
}
