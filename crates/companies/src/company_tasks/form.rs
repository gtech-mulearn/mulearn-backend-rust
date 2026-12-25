//! The two company task forms.
//!
//! - [`model`]: `CompanyTaskCreateSerializer` (a create) and
//!   `CompanyTaskUpdateSerializer` (`PUT`, partial): `hashtag` (unique, the
//!   platform's texts), `title`, `karma`, `description`, `type`, `level`,
//!   and the `skill_ids` taken aside. `usage_count` is no longer read, and
//!   `karma` is from 1 to the platform maximum (W4-COM-23).
//! - [`patch`]: `CompanyTaskPatchSerializer`: `title`, `hashtag` (stripped,
//!   starting with `#`, unique in any case), `description`, `karma`,
//!   `ig_id` and `type_id` (that exist), `channel_id` and `level_id` (an
//!   unknown one clears the column, as Django's `.first()` did) and
//!   `skill_ids` (active skills only).

use platform::form::{Body, CharSpec, Errors, char_field, list_items};
use serde_json::Value;
use sqlx::MySqlConnection;
use tasks::changes::{Changes, Val};
use tasks::fields::{int, key, text};
use tasks::rules::{self, KARMA_MIN};
use tasks::skills;

const HASHTAG: CharSpec = CharSpec::text(75);
const TITLE: CharSpec = CharSpec::text(75);
const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
const ID: CharSpec = CharSpec::text(36);
const NULLABLE_ID: CharSpec = CharSpec { max_length: Some(36), allow_null: true, allow_blank: false, trim: true };

/// A checked body: the columns to write and the skills to link (`None`
/// leaves the links alone).
#[derive(Debug, Default)]
pub struct Checked {
    /// The columns.
    pub changes: Changes,
    /// The skill ids given.
    pub skill_ids: Option<Vec<String>>,
}

/// The create (`create`) or `PUT` form of task `task`.
///
/// # Errors
/// A failed query; field errors in the inner `Err`.
pub async fn model(
    conn: &mut MySqlConnection,
    body: &Body,
    task: Option<&str>,
    create: bool,
) -> sqlx::Result<Result<Checked, Errors>> {
    let mut errors = Errors::default();
    let mut changes = Changes::default();
    if let Some(Some(tag)) = text(body, "hashtag", &HASHTAG, create, &mut errors) {
        match rules::hashtag_clash(conn, &tag, task).await? {
            Some(clash) => errors.add("hashtag", clash),
            None => changes.put("hashtag", Val::Text(Some(tag))),
        }
    }
    if let Some(title) = text(body, "title", &TITLE, create, &mut errors) {
        changes.put("title", Val::Text(title));
    }
    int(body, "karma", "karma", (true, KARMA_MIN), false, &mut changes, &mut errors);
    if let Some(d) = text(body, "description", &DESCRIPTION, false, &mut errors) {
        changes.put("description", Val::Text(d));
    }
    key(conn, body, "type", "type_id", true, create, &mut changes, &mut errors).await?;
    key(conn, body, "level", "level_id", false, create, &mut changes, &mut errors).await?;
    let skill_ids = skills::staff_ids(body);
    if let Some(message) = skill_ids.as_deref().and_then(skills::too_many) {
        errors.add("skill_ids", message);
    }
    Ok(if errors.is_empty() { Ok(Checked { changes, skill_ids }) } else { Err(errors) })
}

/// The `PATCH` hashtag rule: stripped, starting with `#`.
///
/// ```
/// use companies::company_tasks::form::hashtag;
/// assert_eq!(hashtag(" #go "), Ok("#go".into()));
/// assert_eq!(hashtag("go"), Err("hashtag must start with '#'".into()));
/// ```
///
/// # Errors
/// Django's text.
pub fn hashtag(value: &str) -> Result<String, String> {
    let value = platform::py::strip(value);
    if value.starts_with('#') { Ok(value.to_owned()) } else { Err("hashtag must start with '#'".into()) }
}

/// Whether `table` holds `id` (the table name comes from code).
async fn exists(conn: &mut MySqlConnection, table: &str, id: &str) -> sqlx::Result<bool> {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM `{table}` WHERE id = ?)");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(conn).await
}

/// A required reference of the patch: an error naming `what` when unknown.
async fn reference(
    conn: &mut MySqlConnection,
    body: &Body,
    (key, column, table, what): (&str, &'static str, &str, &str),
    out: &mut Changes,
    errors: &mut Errors,
) -> sqlx::Result<()> {
    if let Some(Some(id)) = text(body, key, &ID, false, errors) {
        if exists(conn, table, &id).await? {
            out.put(column, Val::Text(Some(id)));
        } else {
            errors.add(key, format!("{what} with id '{id}' does not exist."));
        }
    }
    Ok(())
}

/// A nullable reference of the patch: an unknown id clears the column.
async fn optional_reference(
    conn: &mut MySqlConnection,
    body: &Body,
    (key, column, table): (&str, &'static str, &str),
    out: &mut Changes,
    errors: &mut Errors,
) -> sqlx::Result<()> {
    match text(body, key, &NULLABLE_ID, false, errors) {
        Some(Some(id)) if !id.is_empty() => {
            let found = exists(conn, table, &id).await?;
            out.put(column, Val::Text(found.then_some(id)));
        }
        Some(_) => out.put(column, Val::Text(None)),
        None => {}
    }
    Ok(())
}

/// The patch's `skill_ids`: a list of ids of at most 36 characters, every
/// one an active skill.
async fn skill_list(conn: &mut MySqlConnection, body: &Body, errors: &mut Errors) -> sqlx::Result<Option<Vec<String>>> {
    let items = match body.list("skill_ids") {
        None => return Ok(None),
        Some(Err(message)) => {
            errors.add("skill_ids", message);
            return Ok(None);
        }
        Some(Ok(items)) => items,
    };
    let ids = match list_items(&items, |v| char_field(v, &ID).map(Option::unwrap_or_default)) {
        Ok(ids) => ids,
        Err(detail) => {
            errors.set("skill_ids", detail);
            return Ok(None);
        }
    };
    Ok(match skills::active_or_unknown(conn, &ids).await? {
        Ok(active) => Some(active),
        Err(unknown) => {
            errors.add("skill_ids", format!("The following skill IDs are invalid or inactive: {}", unknown.join(", ")));
            None
        }
    })
}

/// The `PATCH` form of task `task`.
///
/// # Errors
/// A failed query; field errors in the inner `Err`.
pub async fn patch(conn: &mut MySqlConnection, body: &Body, task: &str) -> sqlx::Result<Result<Checked, Errors>> {
    let mut errors = Errors::default();
    let mut changes = Changes::default();
    if let Some(Some(title)) = text(body, "title", &TITLE, false, &mut errors) {
        changes.put("title", Val::Text(Some(title)));
    }
    if let Some(Some(given)) = text(body, "hashtag", &HASHTAG, false, &mut errors) {
        match hashtag(&given) {
            Err(message) => errors.add("hashtag", message),
            Ok(tag) if rules::hashtag_clash(conn, &tag, Some(task)).await?.is_some() => {
                errors.add("hashtag", format!("A task with hashtag '{tag}' already exists."));
            }
            Ok(tag) => changes.put("hashtag", Val::Text(Some(tag))),
        }
    }
    if let Some(d) = text(body, "description", &DESCRIPTION, false, &mut errors) {
        changes.put("description", Val::Text(d));
    }
    int(body, "karma", "karma", (false, KARMA_MIN), false, &mut changes, &mut errors);
    reference(conn, body, ("ig_id", "ig_id", "interest_group", "Interest Group"), &mut changes, &mut errors).await?;
    reference(conn, body, ("type_id", "type_id", "task_type", "TaskType"), &mut changes, &mut errors).await?;
    optional_reference(conn, body, ("channel_id", "channel_id", "channel"), &mut changes, &mut errors).await?;
    optional_reference(conn, body, ("level_id", "level_id", "level"), &mut changes, &mut errors).await?;
    let skill_ids = skill_list(conn, body, &mut errors).await?;
    Ok(if errors.is_empty() { Ok(Checked { changes, skill_ids }) } else { Err(errors) })
}

/// The patch's 400: Django's general line with the errors under
/// `errors`.
///
/// ```
/// use companies::company_tasks::form::invalid;
/// use platform::envelope::ApiError;
/// use platform::form::Errors;
/// let mut e = Errors::default();
/// e.add("karma", "bad");
/// let ApiError::BadRequest { message, .. } = invalid(e) else { unreachable!() };
/// assert_eq!(message.general[0], "Invalid task submission data.");
/// assert_eq!(message.extra["error_code"], "VALIDATION_ERROR");
/// assert_eq!(message.extra["errors"]["karma"][0], "bad");
/// ```
pub fn invalid(errors: Errors) -> platform::envelope::ApiError {
    let mut extra = Errors::default();
    extra.set("error_code", Value::from("VALIDATION_ERROR"));
    extra.set("errors", Value::Object(errors.0));
    extra.into_message_error_with("Invalid task submission data.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform::envelope::ApiError;
    use serde_json::json;

    #[test]
    fn hashtags_are_stripped_and_start_with_a_hash() {
        assert_eq!(hashtag("  #ship "), Ok("#ship".to_owned()));
        assert_eq!(hashtag("ship #"), Err("hashtag must start with '#'".to_owned()));
    }

    #[test]
    fn patch_errors_sit_under_a_validation_code() {
        let mut e = Errors::default();
        e.add("karma", "Too low.");
        let ApiError::BadRequest { message, .. } = invalid(e) else { panic!("not a 400") };
        assert_eq!(message.general, [Value::from("Invalid task submission data.")]);
        assert_eq!(message.extra["error_code"], "VALIDATION_ERROR");
        assert_eq!(message.extra["errors"], json!({"karma": ["Too low."]}));
    }
}
