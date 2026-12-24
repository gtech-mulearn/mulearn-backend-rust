//! DRF's checks of the `user` columns a person or an Admin edits: name,
//! email, mobile, gender and Discord id, with Django's messages.
//!
//! Uniqueness counts every account, suspended ones too: the unique index
//! does, so a clash is a 400 here and not a 500 from the index (Django's
//! `UniqueValidator` used the active-only manager). An empty mobile or
//! Discord id is stored as `NULL`, because two empty strings would break
//! the unique index.

use serde_json::Value;
use sqlx::{MySqlConnection, MySqlPool};

use crate::form::{CharSpec, Errors, char_field, email_ok};
use crate::sql::Arg;
use crate::{ApiError, py};

/// Accepted `gender` values.
pub const GENDERS: [&str; 4] = ["Male", "Female", "Other", "Prefer not to say"];

/// The unique `user` columns these checks cover, with DRF's label.
const UNIQUE: [(&str, &str); 3] = [("email", "email"), ("mobile", "mobile"), ("discord_id", "discord id")];

/// Whether another account than `user_id` holds `value` in `column` (one
/// of [`UNIQUE`], named in code), compared with the column's collation as
/// the unique index compares.
async fn taken(pool: &MySqlPool, column: &str, value: &str, user_id: &str) -> sqlx::Result<bool> {
    let sql = format!("SELECT 1 FROM `user` WHERE {column} = ? AND id <> ? LIMIT 1");
    let hit: Option<(i32,)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(value).bind(user_id).fetch_optional(pool).await?;
    Ok(hit.is_some())
}

fn already(label: &str) -> String {
    format!("user with this {label} already exists.")
}

/// The gender value, or DRF's choice error.
///
/// ```
/// use platform::user_fields::gender;
/// use serde_json::json;
/// assert_eq!(gender(&json!("Male")), Ok(Some("Male".into())));
/// assert_eq!(gender(&json!("")), Ok(Some(String::new())));
/// assert_eq!(gender(&json!(null)), Ok(None));
/// assert_eq!(gender(&json!("male")), Err("\"male\" is not a valid choice.".into()));
/// assert_eq!(gender(&json!(true)), Err("\"True\" is not a valid choice.".into()));
/// ```
///
/// # Errors
/// DRF's message for a value outside [`GENDERS`].
pub fn gender(v: &Value) -> Result<Option<String>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(Some(String::new())),
        _ => {
            let shown = py::to_str(v);
            if GENDERS.contains(&shown.as_str()) && v.is_string() {
                Ok(Some(shown))
            } else {
                Err(format!("\"{shown}\" is not a valid choice."))
            }
        }
    }
}

/// `full_name`: required text of at most 150 characters.
///
/// ```
/// use platform::user_fields::full_name;
/// use serde_json::json;
/// assert_eq!(full_name(&json!(" Ann ")), Ok(Some("Ann".into())));
/// assert!(full_name(&json!("")).is_err() && full_name(&json!(null)).is_err());
/// ```
///
/// # Errors
/// DRF's `CharField` messages.
pub fn full_name(v: &Value) -> Result<Option<String>, String> {
    char_field(v, &CharSpec::text(150))
}

/// `email` of `user_id`'s account: the clean address, or `None` after
/// adding DRF's messages (in DRF's order) to `errors`.
///
/// # Errors
/// A failed query.
pub async fn email(pool: &MySqlPool, user_id: &str, v: &Value, errors: &mut Errors) -> sqlx::Result<Option<String>> {
    let spec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };
    let value = match char_field(v, &spec) {
        Ok(Some(value)) => value,
        Ok(None) => return Ok(None),
        Err(m) => {
            errors.add("email", m);
            return Ok(None);
        }
    };
    let before = errors.0.len();
    if taken(pool, "email", &value, user_id).await? {
        errors.add("email", already("email"));
    }
    if value.chars().count() > 200 {
        errors.add("email", "Ensure this field has no more than 200 characters.");
    }
    if !email_ok(&value) {
        errors.add("email", "Enter a valid email address.");
    }
    Ok((errors.0.len() == before).then_some(value))
}

/// An optional unique column (`mobile`, `discord_id`): `Some(None)` to
/// clear it (null or empty), `Some(Some(v))` to set it, `None` after adding
/// DRF's messages to `errors`.
async fn optional_unique(
    pool: &MySqlPool,
    user_id: &str,
    (column, label): (&str, &str),
    max: usize,
    v: &Value,
    errors: &mut Errors,
) -> sqlx::Result<Option<Option<String>>> {
    let value = match char_field(v, &CharSpec { max_length: None, ..CharSpec::optional(0) }) {
        Ok(value) => value.filter(|s| !s.is_empty()),
        Err(m) => {
            errors.add(column, m);
            return Ok(None);
        }
    };
    let Some(value) = value else { return Ok(Some(None)) };
    let before = errors.0.len();
    if taken(pool, column, &value, user_id).await? {
        errors.add(column, already(label));
    }
    if value.chars().count() > max {
        errors.add(column, format!("Ensure this field has no more than {max} characters."));
    }
    Ok((errors.0.len() == before).then_some(Some(value)))
}

/// `mobile` (at most 15 characters, unique).
///
/// # Errors
/// A failed query.
pub async fn mobile(
    pool: &MySqlPool,
    user_id: &str,
    v: &Value,
    errors: &mut Errors,
) -> sqlx::Result<Option<Option<String>>> {
    optional_unique(pool, user_id, UNIQUE[1], 15, v, errors).await
}

/// `discord_id` (at most 36 characters, unique).
///
/// # Errors
/// A failed query.
pub async fn discord_id(
    pool: &MySqlPool,
    user_id: &str,
    v: &Value,
    errors: &mut Errors,
) -> sqlx::Result<Option<Option<String>>> {
    optional_unique(pool, user_id, UNIQUE[2], 36, v, errors).await
}

/// The column whose unique index MySQL's duplicate-entry `message` names
/// (`... for key 'user.email'`), if it is one of these checks' columns.
///
/// ```
/// use platform::user_fields::clashing_column;
/// assert_eq!(clashing_column("Duplicate entry 'a@b' for key 'user.email'"), Some("email"));
/// assert_eq!(clashing_column("Duplicate entry 'email' for key 'user.discord_id'"), Some("discord_id"));
/// assert_eq!(clashing_column("Duplicate entry 'x' for key 'user.muid'"), None);
/// assert_eq!(clashing_column("Data too long for column 'email'"), None);
/// ```
pub fn clashing_column(message: &str) -> Option<&'static str> {
    let key = duplicate_key(message)?;
    UNIQUE.into_iter().map(|(c, _)| c).find(|c| *c == key)
}

/// The index a MySQL duplicate-entry `message` names, without its table.
///
/// ```
/// use platform::user_fields::duplicate_key;
/// assert_eq!(duplicate_key("Duplicate entry 'a@mulearn' for key 'user.muid'"), Some("muid"));
/// assert_eq!(duplicate_key("Duplicate entry 'x' for key 'PRIMARY'"), Some("PRIMARY"));
/// assert_eq!(duplicate_key("Data too long for column 'email'"), None);
/// ```
pub fn duplicate_key(message: &str) -> Option<&str> {
    if !message.starts_with("Duplicate entry") {
        return None;
    }
    let key = message.rsplit_once("for key '")?.1.trim_end_matches('\'');
    Some(key.rsplit_once('.').map_or(key, |(_, k)| k))
}

/// A unique-index clash that slipped past the checks (a concurrent edit),
/// as the field's DRF error; `None` for any other error.
pub fn clash(err: &sqlx::Error) -> Option<Errors> {
    let column = clashing_column(err.as_database_error()?.message())?;
    let label = UNIQUE.into_iter().find(|(c, _)| *c == column).map_or(column, |(_, l)| l);
    let mut e = Errors::default();
    e.add(column, already(label));
    Some(e)
}

/// [`clash`] as DRF's `response=serializer.errors` error.
pub fn clash_response(err: &sqlx::Error) -> Option<ApiError> {
    clash(err).map(Errors::into_response_error)
}

/// The `user` columns an edit changes, written in one `UPDATE` of those
/// columns only (never a full-row save, W2-USR-12).
#[derive(Debug, Default)]
pub struct UserUpdate {
    sets: Vec<&'static str>,
    values: Vec<Arg>,
}

impl UserUpdate {
    /// Sets `column` (a name from code) to `value` (`None` is `NULL`).
    pub fn set(&mut self, column: &'static str, value: Option<String>) -> &mut Self {
        self.set_arg(column, Arg::MaybeStr(value))
    }

    /// Sets the flag `column` (a name from code) to `on`.
    pub fn set_bool(&mut self, column: &'static str, on: bool) -> &mut Self {
        self.set_arg(column, Arg::Bool(on))
    }

    fn set_arg(&mut self, column: &'static str, value: Arg) -> &mut Self {
        self.sets.push(column);
        self.values.push(value);
        self
    }

    /// The `SET` list.
    ///
    /// ```
    /// let mut u = platform::user_fields::UserUpdate::default();
    /// u.set("email", Some("a@b".into())).set("mobile", None).set_bool("interested_in_work", true);
    /// assert_eq!(u.sql(), "email = ?, mobile = ?, interested_in_work = ?");
    /// ```
    pub fn sql(&self) -> String {
        self.sets.iter().map(|c| format!("{c} = ?")).collect::<Vec<_>>().join(", ")
    }

    /// Writes the changes to `user_id`'s row; nothing when none were set.
    ///
    /// # Errors
    /// A failed query (a unique clash included: see [`clash`]).
    pub async fn run(self, conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<()> {
        if self.sets.is_empty() {
            return Ok(());
        }
        let sql = format!("UPDATE `user` SET {} WHERE id = ?", self.sql());
        let mut args = self.values;
        args.push(Arg::Str(user_id.to_owned()));
        crate::sql::execute(conn, sql, args).await.map(|_| ())
    }
}
