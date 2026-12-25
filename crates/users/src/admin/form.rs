//! The `PATCH {user_id}/` body, checked field by field in DRF's order
//! (`UserDetailsEditSerializer`), every error collected before answering.
//!
//! Fixes over Django (W2-USR-3, -4, -5):
//! - `id` and `admin` in a body are ignored: the actor comes from the token.
//! - `roles`, `organizations`, `interest_groups`, `department` and
//!   `district` must name rows that exist; duplicates count once.
//! - `roles` and `organizations` name at most [`MAX_LINKS`] rows each
//!   (W2-USR-38); `interest_groups` has the user's group limit.
//! - email, mobile and Discord id must be free across every account
//!   ([`platform::user_fields`]); `graduation_year` has at most 10
//!   characters (the column's size).
//! - `department` may be null: the dashboard sends null for a user
//!   without one, which Django refused.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::NaiveDate;
use platform::form::{Body, CharSpec, Errors, date_field, primary_key_field};
use platform::py;
use platform::sql::fetch_in;
use platform::user_fields;
use serde_json::Value;
use sqlx::MySqlPool;

use platform::permission::role::{INTERN, INTERN_LEAD};

/// The most roles, or organisations, one edit may name.
pub const MAX_LINKS: usize = 100;

/// Adding Intern or Intern Lead here.
pub const NO_INTERN: &str = "Intern and Intern Lead can't be added here. Use roles/user-role/ with a team and dates.";

/// A row a list names: its id as stored and one more column (an
/// organisation's type, a role's title).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The row's id, spelled as stored.
    pub id: String,
    /// `organization.org_type` or `role.title`.
    pub kind: String,
}

/// The checked changes; `None` = not sent, `Some(None)` = set to null.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Edit {
    /// `full_name`.
    pub full_name: Option<String>,
    /// `email`.
    pub email: Option<String>,
    /// `mobile` (empty is null).
    pub mobile: Option<Option<String>>,
    /// `gender`.
    pub gender: Option<Option<String>>,
    /// `dob`.
    pub dob: Option<Option<NaiveDate>>,
    /// `organizations`: each organisation once, with its type.
    pub organizations: Option<Vec<Named>>,
    /// `roles`: each role once, with its title.
    pub roles: Option<Vec<Named>>,
    /// `discord_id` (empty is null).
    pub discord_id: Option<Option<String>>,
    /// `interest_groups`: each group once.
    pub interest_groups: Option<Vec<String>>,
    /// `department`.
    pub department: Option<Option<String>>,
    /// `graduation_year`.
    pub graduation_year: Option<Option<String>>,
    /// `district`.
    pub district: Option<Option<String>>,
}

/// The strings of a list field, each once, in the order sent; DRF's
/// message when the field is not a list of ids.
///
/// ```
/// use users::admin::form::ids_in;
/// use serde_json::json;
/// assert_eq!(ids_in(&[json!("a"), json!("b"), json!("a")]), Ok(vec!["a".to_owned(), "b".to_owned()]));
/// assert_eq!(ids_in(&[json!(1)]), Ok(vec!["1".to_owned()]));
/// assert_eq!(ids_in(&[json!(null)]), Err("This field may not be null.".to_owned()));
/// assert_eq!(ids_in(&[json!(true)]), Err("Incorrect type. Expected pk value, received bool.".to_owned()));
/// ```
///
/// # Errors
/// DRF's `PrimaryKeyRelatedField` message for the first bad item.
pub fn ids_in(items: &[Value]) -> Result<Vec<String>, String> {
    let mut ids: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in items {
        let id = match item {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Null => return Err(platform::form::NULL.to_owned()),
            other => return Err(format!("Incorrect type. Expected pk value, received {}.", py::type_name(other))),
        };
        if seen.insert(id.clone()) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The rows of `table` that `ids` name, each with `column`, in `ids`' order.
/// Ids match as MySQL matches them (case-insensitively), and duplicates
/// that differ only in case count once.
///
/// # Errors
/// `Ok(Err(message))` names the first id with no row.
async fn named(
    pool: &MySqlPool,
    table: &str,
    column: &str,
    ids: &[String],
) -> sqlx::Result<Result<Vec<Named>, String>> {
    if ids.is_empty() {
        return Ok(Ok(Vec::new()));
    }
    let sql = format!("SELECT id, {column} FROM `{table}` WHERE id IN ({{ids}})");
    let rows: Vec<(String, String)> = fetch_in(pool, &sql, &[], ids).await?;
    let found: HashMap<String, (String, String)> =
        rows.into_iter().map(|(id, kind)| (id.to_lowercase(), (id, kind))).collect();
    let mut out: Vec<Named> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for id in ids {
        let Some((stored, kind)) = found.get(&id.to_lowercase()) else {
            return Ok(Err(format!("Invalid pk \"{id}\" - object does not exist.")));
        };
        if seen.insert(stored) {
            out.push(Named { id: stored.clone(), kind: kind.clone() });
        }
    }
    Ok(Ok(out))
}

/// A list field's ids, or `None` after adding its message to `errors`.
fn list_ids(body: &Body, key: &str, errors: &mut Errors) -> Option<Vec<String>> {
    let checked = match body.list(key)? {
        Ok(items) => ids_in(&items),
        Err(m) => Err(m),
    };
    checked.map_err(|m| errors.add(key, m)).ok()
}

/// DRF's message for a list longer than `max`.
///
/// ```
/// assert_eq!(users::admin::form::too_long(2), "Ensure this field has no more than 2 elements.");
/// ```
pub fn too_long(max: usize) -> String {
    format!("Ensure this field has no more than {max} elements.")
}

/// A list of at most [`MAX_LINKS`] row ids that must exist, with their
/// `column`; the cap is checked before any lookup.
async fn rows_of(
    pool: &MySqlPool,
    body: &Body,
    (key, table, column): (&str, &str, &str),
    errors: &mut Errors,
) -> sqlx::Result<Option<Vec<Named>>> {
    let Some(ids) = list_ids(body, key, errors) else { return Ok(None) };
    if ids.len() > MAX_LINKS {
        errors.add(key, too_long(MAX_LINKS));
        return Ok(None);
    }
    Ok(named(pool, table, column, &ids).await?.map_err(|m| errors.add(key, m)).ok())
}

/// Role ids of `user_id`'s links.
async fn held_roles(pool: &MySqlPool, user_id: &str) -> sqlx::Result<BTreeSet<String>> {
    let ids: Vec<String> = sqlx::query_scalar("SELECT role_id FROM user_role_link WHERE user_id = ?")
        .bind(user_id)
        .fetch_all(pool)
        .await?;
    Ok(ids.into_iter().collect())
}

/// Whether `wanted` adds Intern or Intern Lead to the roles in `held`.
///
/// ```
/// use std::collections::BTreeSet;
/// use users::admin::form::{Named, adds_intern};
/// let role = |id: &str, kind: &str| Named { id: id.into(), kind: kind.into() };
/// let held: BTreeSet<String> = ["i".to_owned()].into();
/// assert!(!adds_intern(&[role("i", "Intern"), role("s", "Student")], &held));
/// assert!(adds_intern(&[role("l", "Intern Lead")], &held));
/// ```
pub fn adds_intern(wanted: &[Named], held: &BTreeSet<String>) -> bool {
    wanted.iter().any(|r| !held.contains(&r.id) && (r.kind == INTERN || r.kind == INTERN_LEAD))
}

/// Checks every field of `body` for an edit of `user_id`.
///
/// # Errors
/// `Ok(Err(errors))` holds DRF's field errors.
pub async fn check(pool: &MySqlPool, user_id: &str, body: &Body) -> sqlx::Result<Result<Edit, Errors>> {
    let mut e = Errors::default();
    let mut edit = Edit::default();
    if let Some(v) = body.get("full_name") {
        edit.full_name = user_fields::full_name(v).map_err(|m| e.add("full_name", m)).ok().flatten();
    }
    if let Some(v) = body.get("email") {
        edit.email = user_fields::email(pool, user_id, v, &mut e).await?;
    }
    if let Some(v) = body.get("mobile") {
        edit.mobile = user_fields::mobile(pool, user_id, v, &mut e).await?;
    }
    if let Some(v) = body.get("gender") {
        edit.gender = user_fields::gender(v).map_err(|m| e.add("gender", m)).ok();
    }
    if let Some(v) = body.get("dob") {
        edit.dob = date_field(v).map_err(|m| e.add("dob", m)).ok();
    }
    edit.organizations = rows_of(pool, body, ("organizations", "organization", "org_type"), &mut e).await?;
    if let Some(roles) = rows_of(pool, body, ("roles", "role", "title"), &mut e).await? {
        if adds_intern(&roles, &held_roles(pool, user_id).await?) {
            e.add("roles", NO_INTERN);
        } else {
            edit.roles = Some(roles);
        }
    }
    if let Some(v) = body.get("discord_id") {
        edit.discord_id = user_fields::discord_id(pool, user_id, v, &mut e).await?;
    }
    if let Some(ids) = list_ids(body, "interest_groups", &mut e) {
        let max = platform::ig_limits::for_user(pool, user_id).await?;
        if ids.len() > usize::from(max) {
            e.add("interest_groups", format!("Cannot select more than {max} interest groups"));
        } else {
            let found = named(pool, "interest_group", "name", &ids).await?;
            edit.interest_groups =
                found.map(|g| g.into_iter().map(|n| n.id).collect()).map_err(|m| e.add("interest_groups", m)).ok();
        }
    }
    if let Some(v) = body.get("department") {
        edit.department =
            primary_key_field(pool, "department", v, true).await?.map_err(|m| e.add("department", m)).ok();
    }
    let year = CharSpec { max_length: Some(10), allow_null: true, allow_blank: false, trim: true };
    if body.get("graduation_year").is_some() {
        edit.graduation_year = body.char("graduation_year", &year, false).map_err(|m| e.add("graduation_year", m)).ok();
    }
    if let Some(v) = body.get("district") {
        edit.district = primary_key_field(pool, "district", v, true).await?.map_err(|m| e.add("district", m)).ok();
    }
    Ok(if e.is_empty() { Ok(edit) } else { Err(e) })
}
