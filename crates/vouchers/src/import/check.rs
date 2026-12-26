//! The per-row checks of the import, in order, the first failure giving the
//! row's `error`: the holder (an active account's muid, casefolded), never
//! the caller; the live task (hashtag, casefolded); karma 1 to
//! 2,147,483,647; the month; the week when one is given; description and
//! event within `voucher_log`'s 50 characters; not a repeat of an earlier
//! row of the file. The duplicate rule against this year's vouchers runs
//! when the rows are written ([`crate::store::issue`]).

use std::collections::{HashMap, HashSet};

use platform::form::{CharSpec, char_field, integer_field};
use platform::py;
use platform::search::fold;
use platform::sheet_rows::Row;
use serde_json::{Value, json};

use super::HEADERS;
use crate::form::{self, KARMA_MAX, SELF_ISSUE};
use crate::lookup::{Key, SHARED_HASHTAG};
use crate::store::Draft;

/// A repeat of an earlier row of the same file (W5-KV-5).
pub const REPEATED: &str = "Duplicate row in the file.";
/// `voucher_log.description` and `.event` hold 50 characters (W5-KV-15).
pub const TEXT_MAX: usize = 50;

/// An account a row may name.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Holder {
    /// `user.id`.
    pub id: String,
    /// `user.muid`.
    pub muid: String,
    /// `user.full_name`.
    pub full_name: String,
}

/// A live task a row may name.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct TaskRef {
    /// `task_list.id`.
    pub id: String,
    /// `task_list.hashtag`.
    pub hashtag: String,
}

/// What the file's rows name, by casefolded muid and hashtag.
#[derive(Debug, Default)]
pub struct Known {
    /// Active accounts.
    pub users: HashMap<String, Holder>,
    /// Live tasks; two under one folded hashtag are ambiguous (`None`).
    pub tasks: HashMap<String, Option<TaskRef>>,
}

impl Known {
    /// The maps over what the lookups found.
    #[must_use]
    pub fn new(users: Vec<Holder>, tasks: Vec<TaskRef>) -> Self {
        let mut known = Self { users: users.into_iter().map(|u| (fold(&u.muid), u)).collect(), tasks: HashMap::new() };
        for task in tasks {
            known.tasks.entry(fold(&task.hashtag)).and_modify(|t| *t = None).or_insert(Some(task));
        }
        known
    }
}

/// A row that passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Valid {
    /// The row's position among the file's rows.
    pub at: usize,
    /// The voucher to issue.
    pub draft: Draft,
    /// Its holder.
    pub holder: Holder,
    /// Its task's hashtag.
    pub hashtag: String,
}

/// The rows sorted by outcome.
#[derive(Debug, Default)]
pub struct Checked {
    /// Rows to issue, in file order.
    pub valid: Vec<Valid>,
    /// Rows refused: position and error.
    pub failed: Vec<(usize, String)>,
}

/// A cell, `None` for a missing or null one.
fn cell<'a>(row: &'a Row, key: &str) -> Option<&'a Value> {
    row.get(key).filter(|v| !v.is_null())
}

/// A cell as Python's `str()` (`None` for a missing one).
fn shown(row: &Row, key: &str) -> String {
    cell(row, key).map_or_else(|| "None".to_owned(), py::to_str)
}

/// A truthy cell's text.
fn given(row: &Row, key: &str) -> Option<String> {
    cell(row, key).filter(|v| py::truthy(v)).map(py::to_str)
}

/// The karma cell: Django's "Karma cannot be 0", then the field's rules.
fn karma(row: &Row) -> Result<i32, String> {
    let Some(v) = cell(row, "karma") else { return Err(format!("karma: {}", platform::form::NULL)) };
    if v.as_f64() == Some(0.0) {
        return Err("Karma cannot be 0".to_owned());
    }
    let n = integer_field(v, Some(1), Some(KARMA_MAX)).map_err(|m| format!("karma: {m}"))?;
    i32::try_from(n).map_err(|_| format!("karma: {}", form::BAD_KARMA))
}

/// A description or event cell: text of at most [`TEXT_MAX`] characters,
/// `None` when blank.
fn text(row: &Row, key: &str) -> Result<Option<String>, String> {
    let Some(v) = cell(row, key) else { return Ok(None) };
    let value = char_field(v, &CharSpec::optional(TEXT_MAX)).map_err(|m| format!("{key}: {m}"))?;
    Ok(value.filter(|t| !t.is_empty()))
}

/// One row's checks, without the repeat check.
///
/// # Errors
/// The row's `error`.
pub fn check(at: usize, row: &Row, known: &Known, caller: &str) -> Result<Valid, String> {
    let holder = given(row, "muid")
        .and_then(|m| known.users.get(&fold(&m)))
        .ok_or_else(|| format!("Invalid muid: {}", shown(row, "muid")))?;
    if holder.id == caller {
        return Err(SELF_ISSUE.to_owned());
    }
    let task = match given(row, "hashtag").and_then(|h| known.tasks.get(&fold(&h))) {
        None => return Err(format!("Invalid task hashtag: {}", shown(row, "hashtag"))),
        Some(None) => return Err(SHARED_HASHTAG.to_owned()),
        Some(Some(task)) => task,
    };
    let karma = karma(row)?;
    let month = given(row, "month").ok_or_else(|| "Month cannot be empty".to_owned())?;
    let month = form::month(&month)?;
    let week = given(row, "week").map(|w| form::week(&w)).transpose()?;
    let description = text(row, "description")?;
    let event = text(row, "event")?;
    let key = Key { user_id: holder.id.clone(), task_id: task.id.clone(), month, week };
    Ok(Valid {
        at,
        draft: Draft { key, karma, description, event },
        holder: holder.clone(),
        hashtag: task.hashtag.clone(),
    })
}

/// Every row's outcome; a row repeating an earlier valid row's holder,
/// task, month and week fails with [`REPEATED`].
#[must_use]
pub fn classify(rows: &[Row], known: &Known, caller: &str) -> Checked {
    let mut out = Checked::default();
    let mut seen = HashSet::new();
    for (at, row) in rows.iter().enumerate() {
        match check(at, row, known, caller) {
            Ok(valid) if !seen.insert(valid.draft.key.clone()) => out.failed.push((at, REPEATED.to_owned())),
            Ok(valid) => out.valid.push(valid),
            Err(error) => out.failed.push((at, error)),
        }
    }
    out
}

/// A failed row: the seven columns as text or `null`, then `error`
/// (W5-KV-8).
///
/// ```
/// let row = serde_json::json!({"muid": 12, "karma": null, "x": 1}).as_object().unwrap().clone();
/// let v = vouchers::import::check::failed_row(&row, "Invalid muid: 12");
/// assert_eq!(v, serde_json::json!({"muid": "12", "karma": null, "hashtag": null, "month": null, "week": null,
///     "description": null, "event": null, "error": "Invalid muid: 12"}));
/// ```
#[must_use]
pub fn failed_row(row: &Row, error: &str) -> Value {
    let mut out: serde_json::Map<String, Value> =
        HEADERS.iter().map(|h| ((*h).to_owned(), cell(row, h).map_or(Value::Null, |v| json!(py::to_str(v))))).collect();
    out.insert("error".into(), json!(error));
    Value::Object(out)
}

/// A success row: `{muid, code, user, task, karma, month, week, description, event}`.
#[must_use]
pub fn success_row(valid: &Valid, code: &str) -> Value {
    let d = &valid.draft;
    json!({
        "muid": valid.holder.muid,
        "code": code,
        "user": valid.holder.full_name,
        "task": valid.hashtag,
        "karma": d.karma,
        "month": d.key.month,
        "week": d.key.week,
        "description": d.description,
        "event": d.event,
    })
}
