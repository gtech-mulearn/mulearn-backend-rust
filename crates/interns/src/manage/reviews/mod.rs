//! `manage-interns/reviews/` (Django `manage/reviews/review_views.py`):
//! Admins and Leads read timesheets and monthly reviews in their scope,
//! note a timesheet, and approve or reject a monthly review.
//!
//! Nobody notes or reviews their own record (F-Q2, W4-INT-2). The monthly
//! answer spells "approved" and "rejected" (F-Q11, W4-INT-19), and its
//! `leave_days` leave working from home out (F-Q7, W4-INT-20).

pub mod monthly;
pub mod timesheets;

use std::collections::HashMap;

use platform::sql::{Arg, Where};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::refs;

/// `by_current_members` for a table aliased `alias` with `user_id` and
/// `team_id`.
fn current_member(alias: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM user_intern_team_link cm WHERE cm.user_id = {alias}.user_id AND cm.team_id = {alias}.team_id \
         AND cm.is_current = 1)"
    )
}

/// The owners' `user_name` and `muid`, one query for the page.
async fn owners(pool: &MySqlPool, ids: &[&str]) -> sqlx::Result<HashMap<String, refs::UserRef>> {
    refs::users(pool, ids).await
}

/// Puts `user_id`, `user_name` and `muid` first in a rendered row.
fn with_owner(row: Value, user_id: &str, owners: &HashMap<String, refs::UserRef>) -> Value {
    let owner = owners.get(user_id);
    let mut out = serde_json::Map::new();
    let mut row = match row {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    };
    if let Some(id) = row.shift_remove("id") {
        out.insert("id".into(), id);
    }
    out.insert("user_id".into(), json!(user_id));
    out.insert("user_name".into(), json!(owner.and_then(|o| o.full_name.clone())));
    out.insert("muid".into(), json!(owner.map(|o| o.muid.clone())));
    out.extend(row);
    Value::Object(out)
}

/// The shared filters of the two lists: scope, current members unless
/// `include_former`, an Admin's `team_id`, an exact `muid`.
fn filters(scope: &super::Scope, raw: Option<&str>, alias: &str) -> Where {
    use platform::pagination::query_last;
    let mut w = Where::default();
    scope.filter(&mut w, &format!("{alias}.team_id"));
    if !super::tasks::flag(raw, "include_former") {
        w.and(current_member(alias), []);
    }
    if let Some(team) = query_last(raw, "team_id").filter(|t| !t.is_empty() && scope.admin) {
        w.and(format!("{alias}.team_id = ?"), [Arg::Str(team)]);
    }
    if let Some(muid) = query_last(raw, "muid").filter(|m| !m.is_empty()) {
        w.and("u.muid = ?", [Arg::Str(muid)]);
    }
    w
}

/// A timesheet note: required text, trimmed, at most 300 characters.
///
/// ```
/// use interns::manage::reviews::note_form;
/// use serde_json::json;
/// assert_eq!(note_form(Some(&json!(" fine "))), Ok("fine".into()));
/// assert_eq!(note_form(Some(&json!("  "))).unwrap_err(), "review_note is required.");
/// assert_eq!(note_form(Some(&json!(3))).unwrap_err(), "review_note is required.");
/// assert_eq!(note_form(Some(&json!("x".repeat(301)))).unwrap_err(), "review_note cannot exceed 300 characters.");
/// ```
///
/// # Errors
/// Django's messages.
pub fn note_form(note: Option<&Value>) -> Result<String, String> {
    let note = note.and_then(Value::as_str).map(platform::py::strip).filter(|n| !n.is_empty());
    let Some(note) = note else { return Err("review_note is required.".into()) };
    if note.chars().count() > super::leave::NOTE_MAX {
        return Err(format!("review_note cannot exceed {} characters.", super::leave::NOTE_MAX));
    }
    Ok(note.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_comes_after_the_id() {
        let owners: HashMap<String, refs::UserRef> =
            [("u".to_owned(), refs::UserRef { id: "u".into(), full_name: Some("A".into()), muid: "a@m".into() })]
                .into();
        let row = with_owner(json!({"id": "r", "year": 2026}), "u", &owners);
        let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["id", "user_id", "user_name", "muid", "year"]);
        assert_eq!(with_owner(json!({"id": "r"}), "x", &owners)["muid"], Value::Null);
        assert!(current_member("t").contains("cm.user_id = t.user_id"));
    }
}
