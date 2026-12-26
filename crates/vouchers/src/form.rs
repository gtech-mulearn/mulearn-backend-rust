//! The create and edit bodies (`VoucherLogCreateSerializer`,
//! `VoucherLogUpdateSerializer`, strict) and the field rules the import
//! shares with them.
//!
//! Field checks that need no database run here; the holder and task
//! lookups are in [`crate::lookup`].

use platform::form::{Body, CharSpec, Errors, NULL, char_field, integer_field};
use serde_json::Value;

/// The months a voucher may name, exactly (`ALLOWED_MONTHS`).
pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The weeks a voucher may name (`ALLOWED_WEEKS`).
pub const WEEKS: [&str; 5] = ["W1", "W2", "W3", "W4", "W5"];

/// The largest karma a voucher may carry: `voucher_log.karma` is an `INT`
/// (W5-KV-1).
pub const KARMA_MAX: i64 = 2_147_483_647;

/// A karma out of range (Django's text for one below 1).
pub const BAD_KARMA: &str = "Enter a valid karma";
/// A holder who is the caller (W5-KV-1).
pub const SELF_ISSUE: &str = "You cannot issue a voucher to yourself.";
/// The duplicate rule's refusal.
pub const DUPLICATE: &str = "Voucher already exists for this user, task, month, and week.";

/// The create body's fields, in the serializer's order.
pub const CREATE_FIELDS: [&str; 5] = ["user", "task", "karma", "month", "week"];
/// The edit body's fields, in the serializer's order.
pub const EDIT_FIELDS: [&str; 5] = ["new_user", "hashtag", "new_karma", "new_month", "new_week"];

/// `Month must be one of [...]`, the list as Python prints it.
///
/// ```
/// assert!(vouchers::form::month_refusal().starts_with("Month must be one of ['January', 'February', "));
/// assert_eq!(vouchers::form::week_refusal(), "Week must be one of ['W1', 'W2', 'W3', 'W4', 'W5']");
/// ```
#[must_use]
pub fn month_refusal() -> String {
    format!("Month must be one of {}", py_list(&MONTHS))
}

/// `Week must be one of [...]`.
#[must_use]
pub fn week_refusal() -> String {
    format!("Week must be one of {}", py_list(&WEEKS))
}

fn py_list(items: &[&str]) -> String {
    let quoted: Vec<String> = items.iter().map(|i| format!("'{i}'")).collect();
    format!("[{}]", quoted.join(", "))
}

/// A karma within 1 to [`KARMA_MAX`], or [`BAD_KARMA`] (the field's
/// integer errors first).
///
/// ```
/// use serde_json::json;
/// use vouchers::form::{BAD_KARMA, karma};
/// assert_eq!(karma(&json!(5)), Ok(5));
/// assert_eq!(karma(&json!("2147483647")), Ok(2_147_483_647));
/// assert_eq!(karma(&json!(0)), Err(BAD_KARMA.into()));
/// assert_eq!(karma(&json!(2_147_483_648_i64)), Err(BAD_KARMA.into()));
/// assert_eq!(karma(&json!("x")), Err("A valid integer is required.".into()));
/// ```
///
/// # Errors
/// The field's message.
pub fn karma(v: &Value) -> Result<i32, String> {
    match integer_field(v, Some(1), Some(KARMA_MAX)) {
        Ok(n) => i32::try_from(n).map_err(|_| BAD_KARMA.to_owned()),
        Err(bound) if bound.starts_with("Ensure this value") => Err(BAD_KARMA.to_owned()),
        Err(other) => Err(other),
    }
}

/// A month of [`MONTHS`], exactly.
///
/// # Errors
/// [`month_refusal`].
pub fn month(text: &str) -> Result<String, String> {
    MONTHS.contains(&text).then(|| text.to_owned()).ok_or_else(month_refusal)
}

/// A week of [`WEEKS`], exactly.
///
/// # Errors
/// [`week_refusal`].
pub fn week(text: &str) -> Result<String, String> {
    WEEKS.contains(&text).then(|| text.to_owned()).ok_or_else(week_refusal)
}

/// The create serializer's checked fields; the holder and task are still
/// the text sent (a muid or email, a hashtag).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Create {
    /// `user`: a muid or an email.
    pub user: String,
    /// `task`: a hashtag.
    pub task: String,
    /// `karma`.
    pub karma: i32,
    /// `month`.
    pub month: String,
    /// `week`.
    pub week: String,
}

/// The edit serializer's checked fields, each `None` when not sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    /// `new_user`: a muid or an email.
    pub user: Option<String>,
    /// `hashtag`.
    pub task: Option<String>,
    /// `new_karma`.
    pub karma: Option<i32>,
    /// `new_month`.
    pub month: Option<String>,
    /// `new_week`.
    pub week: Option<String>,
}

/// A `CharField` without a length limit: no null, no blank, trimmed.
const TEXT: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// One `CharField` and its check, the error under `key`; `required` is the
/// text for a missing field.
fn field<T>(
    body: &Body,
    e: &mut Errors,
    key: &str,
    required: Option<&str>,
    check: impl Fn(String) -> Result<T, String>,
) -> Option<T> {
    let Some(v) = body.get(key) else {
        if let Some(text) = required {
            e.add(key, text);
        }
        return None;
    };
    char_field(v, &TEXT).and_then(|text| check(text.unwrap_or_default())).map_err(|msg| e.add(key, msg)).ok()
}

/// One `IntegerField` read with [`karma`], the error under `key`.
fn karma_of(body: &Body, e: &mut Errors, key: &str, required: Option<&str>) -> Option<i32> {
    match body.get(key) {
        None => {
            if let Some(text) = required {
                e.add(key, text);
            }
            None
        }
        Some(Value::Null) => {
            e.add(key, NULL);
            None
        }
        Some(v) => karma(v).map_err(|m| e.add(key, m)).ok(),
    }
}

/// Strict fields first, alone; then every field's error.
fn unknown(body: &Body, fields: &[&str]) -> Result<(), Errors> {
    match body.shape_errors().or_else(|| body.unknown_fields(fields)) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// The create body, or DRF's field errors (`"<field> field must not be left
/// blank."` when missing).
///
/// # Errors
/// The field errors.
pub fn create(body: &Body) -> Result<Create, Errors> {
    unknown(body, &CREATE_FIELDS)?;
    let mut e = Errors::default();
    let blank = |key: &str| format!("{key} field must not be left blank.");
    let user = field(body, &mut e, "user", Some(&blank("user")), Ok);
    let task = field(body, &mut e, "task", Some(&blank("task")), Ok);
    let karma = karma_of(body, &mut e, "karma", Some(&blank("karma")));
    let month = field(body, &mut e, "month", Some(&blank("month")), |t| month(&t));
    let week = field(body, &mut e, "week", Some(&blank("week")), |t| week(&t));
    match (user, task, karma, month, week) {
        (Some(user), Some(task), Some(karma), Some(month), Some(week)) if e.is_empty() => {
            Ok(Create { user, task, karma, month, week })
        }
        _ => Err(e),
    }
}

/// The edit body, or DRF's field errors.
///
/// # Errors
/// The field errors.
pub fn edit(body: &Body) -> Result<Edit, Errors> {
    unknown(body, &EDIT_FIELDS)?;
    let mut e = Errors::default();
    let out = Edit {
        user: field(body, &mut e, "new_user", None, Ok),
        task: field(body, &mut e, "hashtag", None, Ok),
        karma: karma_of(body, &mut e, "new_karma", None),
        month: field(body, &mut e, "new_month", None, |t| month(&t)),
        week: field(body, &mut e, "new_week", None, |t| week(&t)),
    };
    if e.is_empty() { Ok(out) } else { Err(e) }
}

#[cfg(test)]
mod tests;
