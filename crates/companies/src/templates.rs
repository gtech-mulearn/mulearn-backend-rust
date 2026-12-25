//! Saved templates: `GET`/`POST events/templates/` and
//! `DELETE events/templates/{id}/` (Django
//! `CompanyEventTemplateListCreateAPI`, `CompanyEventTemplateDetailAPI`), and
//! `GET`/`POST tasks/templates/` and `DELETE tasks/templates/{id}/`
//! (`CompanyTaskTemplateListCreateAPI`, `CompanyTaskTemplateDetailAPI`).
//!
//! Every company actor reads its company's templates, newest first
//! (W4-COM-33); the owner or a co-admin saves and deletes them. A save needs
//! a `title`; Django stored the other fields unchecked and answered 500 on
//! bad types, a bad `type_id` or long text, while here they are DRF field
//! errors (W4-COM-19): lengths of the columns, whole numbers (a duration of
//! at least one minute, a karma within the task rules), and a task type
//! that exists.

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_message, ok_with};
use platform::form::{Body, CharSpec, Errors, char_field, integer_field, primary_key_field};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::CompaniesState;
use crate::actor::{self, wanted};
use crate::staff::{MAX_ROWS, NO_PROFILE, acting};

/// A save refused to a caller who does not manage the company.
pub const SAVE: &str = "You must be the company owner or an accepted co-admin to save templates.";
/// A delete refused to a caller who does not manage the company.
pub const DELETE: &str = "You must be the company owner or an accepted co-admin to delete templates.";

/// The two kinds of template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `company_event_template`.
    Event,
    /// `company_task_template`.
    Task,
}

impl Kind {
    /// The table (from code, never from a request).
    pub fn table(self) -> &'static str {
        match self {
            Self::Event => "company_event_template",
            Self::Task => "company_task_template",
        }
    }

    /// The longest title the column holds.
    pub fn title_length(self) -> usize {
        match self {
            Self::Event => 200,
            Self::Task => 75,
        }
    }

    /// The success text of a save or a delete.
    ///
    /// ```
    /// use companies::templates::Kind;
    /// assert_eq!(Kind::Task.done("saved"), "Task template saved successfully.");
    /// assert_eq!(Kind::Event.done("deleted"), "Event template deleted successfully.");
    /// ```
    pub fn done(self, word: &str) -> String {
        let name = match self {
            Self::Event => "Event",
            Self::Task => "Task",
        };
        format!("{name} template {word} successfully.")
    }
}

/// `key` as optional text of at most `max` characters, kept as given.
fn text(body: &Body, key: &str, max: Option<usize>, errors: &mut Errors) -> Option<String> {
    let spec = CharSpec { max_length: max, allow_null: true, allow_blank: true, trim: false };
    match body.get(key).map(|v| char_field(v, &spec)) {
        Some(Ok(v)) => v,
        Some(Err(m)) => {
            errors.add(key, m);
            None
        }
        None => None,
    }
}

/// `key` as an optional whole number from `min` to `max`; null and `""` are
/// none.
///
/// ```
/// use companies::templates::number;
/// use platform::form::{Body, Errors};
/// use serde_json::json;
/// let body = Body::from_json(json!({"a": "45", "b": "", "c": 0, "d": "x"}).as_object().unwrap().clone());
/// let mut e = Errors::default();
/// assert_eq!(number(&body, "a", 1, 90, &mut e), Some(45));
/// assert_eq!(number(&body, "b", 1, 90, &mut e), None);
/// assert_eq!(number(&body, "z", 1, 90, &mut e), None);
/// assert!(e.is_empty());
/// assert_eq!(number(&body, "c", 1, 90, &mut e), None);
/// assert_eq!(number(&body, "d", 1, 90, &mut e), None);
/// assert_eq!(e.0["c"][0], "Ensure this value is greater than or equal to 1.");
/// assert_eq!(e.0["d"][0], "A valid integer is required.");
/// ```
pub fn number(body: &Body, key: &str, min: i64, max: i64, errors: &mut Errors) -> Option<i64> {
    match body.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(v) => integer_field(v, Some(min), Some(max)).map_err(|m| errors.add(key, m)).ok(),
    }
}

/// The checked title: Django's 400 when it is missing or falsy, else a field
/// error past the column's length.
fn title(body: &Body, kind: Kind, errors: &mut Errors) -> ApiResult<Option<String>> {
    let Some(v) = body.truthy("title") else { return Err(ApiError::bad("title is required.")) };
    let spec = CharSpec { max_length: Some(kind.title_length()), allow_null: false, allow_blank: false, trim: false };
    Ok(char_field(v, &spec).map_err(|m| errors.add("title", m)).ok().flatten())
}

/// The company of a manager, on `conn`.
async fn manager(conn: &mut MySqlConnection, user: &AuthUser, raw: Option<&str>, refusal: &str) -> ApiResult<String> {
    Ok(actor::manager(conn, user.id(), wanted(raw).as_deref(), refusal).await?.company.id)
}

#[derive(sqlx::FromRow)]
struct EventRow {
    id: String,
    title: String,
    description: Option<String>,
    event_type: Option<String>,
    default_duration_minutes: Option<i32>,
}

#[derive(sqlx::FromRow)]
struct TaskRow {
    id: String,
    title: String,
    hashtag_prefix: Option<String>,
    description: Option<String>,
    karma: Option<i32>,
    type_id: Option<String>,
    type_title: Option<String>,
}

/// `GET events/templates/`.
pub async fn events(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let a = acting(&st.core.pool, user.id(), raw.as_deref(), ApiError::coded(403, NO_PROFILE)).await?;
    let sql = format!(
        "SELECT id, title, description, event_type, default_duration_minutes FROM company_event_template
          WHERE company_id = ? ORDER BY created_at DESC, id LIMIT {MAX_ROWS}"
    );
    let rows: Vec<EventRow> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&a.company.id).fetch_all(&st.core.pool).await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|t| {
            json!({"id": t.id, "title": t.title, "description": t.description, "event_type": t.event_type,
                   "default_duration_minutes": t.default_duration_minutes})
        })
        .collect();
    Ok(ok(&json!({ "data": data })))
}

/// `GET tasks/templates/`.
pub async fn tasks(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let a = acting(&st.core.pool, user.id(), raw.as_deref(), ApiError::coded(403, NO_PROFILE)).await?;
    let sql = format!(
        "SELECT t.id, t.title, t.hashtag_prefix, t.description, t.karma, t.type_id, y.title AS type_title
           FROM company_task_template t LEFT JOIN task_type y ON y.id = t.type_id
          WHERE t.company_id = ? ORDER BY t.created_at DESC, t.id LIMIT {MAX_ROWS}"
    );
    let rows: Vec<TaskRow> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&a.company.id).fetch_all(&st.core.pool).await?;
    let data: Vec<Value> = rows
        .into_iter()
        .map(|t| {
            json!({"id": t.id, "title": t.title, "hashtag_prefix": t.hashtag_prefix, "description": t.description,
                   "karma": t.karma, "type_id": t.type_id, "type_title": t.type_title})
        })
        .collect();
    Ok(ok(&json!({ "data": data })))
}

/// `POST events/templates/`.
pub async fn save_event(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let company = manager(&mut conn, &user, raw.as_deref(), SAVE).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let mut errors = Errors::default();
    let title = title(&body, Kind::Event, &mut errors)?;
    let description = text(&body, "description", None, &mut errors);
    let event_type = text(&body, "event_type", Some(50), &mut errors);
    let minutes = number(&body, "default_duration_minutes", 1, i64::from(i32::MAX), &mut errors);
    if !errors.is_empty() {
        return Err(errors.into_message_error());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO company_event_template (id, company_id, title, description, event_type, default_duration_minutes,
            created_by, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&company)
    .bind(title)
    .bind(description)
    .bind(event_type)
    .bind(minutes)
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(ok_with(&Message::general(Kind::Event.done("saved")), &json!({ "id": id })))
}

/// `POST tasks/templates/`.
pub async fn save_task(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let company = manager(&mut conn, &user, raw.as_deref(), SAVE).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let mut errors = Errors::default();
    let title = title(&body, Kind::Task, &mut errors)?;
    let prefix = text(&body, "hashtag_prefix", Some(75), &mut errors);
    let description = text(&body, "description", None, &mut errors);
    let karma = number(&body, "karma", tasks::rules::KARMA_MIN, tasks::rules::INT_MAX, &mut errors);
    let kind = match body.get("type_id") {
        Some(v) => primary_key_field(&mut *conn, "task_type", v, true)
            .await?
            .map_err(|m| errors.add("type_id", m))
            .ok()
            .flatten(),
        None => None,
    };
    if !errors.is_empty() {
        return Err(errors.into_message_error());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO company_task_template (id, company_id, title, hashtag_prefix, description, karma, type_id,
            created_by, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&company)
    .bind(title)
    .bind(prefix)
    .bind(description)
    .bind(karma)
    .bind(kind)
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(ok_with(&Message::general(Kind::Task.done("saved")), &json!({ "id": id })))
}

/// Deletes the `kind` template `id` of the caller's company.
async fn remove(st: &CompaniesState, user: &AuthUser, raw: Option<&str>, kind: Kind, id: &str) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let company = manager(&mut conn, user, raw, DELETE).await?;
    let sql = format!("DELETE FROM {} WHERE id = ? AND company_id = ?", kind.table());
    let gone = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id).bind(&company).execute(&mut *conn).await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::coded(404, "Template not found."));
    }
    Ok(ok_message(kind.done("deleted")))
}

/// `DELETE events/templates/{id}/`.
pub async fn delete_event(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    remove(&st, &user, raw.as_deref(), Kind::Event, &id).await
}

/// `DELETE tasks/templates/{id}/`.
pub async fn delete_task(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    remove(&st, &user, raw.as_deref(), Kind::Task, &id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: Value) -> Body {
        match v {
            Value::Object(m) => Body::from_json(m),
            _ => Body::default(),
        }
    }

    #[test]
    fn kinds_name_their_tables_and_title_lengths() {
        assert_eq!(Kind::Event.table(), "company_event_template");
        assert_eq!(Kind::Task.table(), "company_task_template");
        assert_eq!((Kind::Event.title_length(), Kind::Task.title_length()), (200, 75));
    }

    #[test]
    fn a_title_is_required_then_checked_for_length() {
        let mut e = Errors::default();
        assert!(title(&body(json!({"title": ""})), Kind::Task, &mut e).is_err());
        assert!(title(&body(json!({})), Kind::Task, &mut e).is_err());
        assert_eq!(title(&body(json!({"title": " T "})), Kind::Task, &mut e).ok().flatten().as_deref(), Some(" T "));
        assert!(e.is_empty());
        assert_eq!(title(&body(json!({"title": "x".repeat(76)})), Kind::Task, &mut e).ok().flatten(), None);
        assert!(e.0.contains_key("title"));
        let mut e = Errors::default();
        let _ = title(&body(json!({"title": "x".repeat(200)})), Kind::Event, &mut e);
        assert!(e.is_empty());
    }

    #[test]
    fn texts_are_optional_bounded_and_kept_as_given() {
        let b = body(json!({"a": " x ", "b": null, "c": "long", "d": 5}));
        let mut e = Errors::default();
        assert_eq!(text(&b, "a", Some(3), &mut e).as_deref(), Some(" x "));
        assert_eq!(text(&b, "b", Some(3), &mut e), None);
        assert_eq!(text(&b, "z", Some(3), &mut e), None);
        assert!(e.is_empty());
        assert_eq!(text(&b, "c", Some(3), &mut e), None);
        assert!(e.0.contains_key("c"));
        assert_eq!(text(&b, "d", None, &mut e).as_deref(), Some("5"));
    }
}
