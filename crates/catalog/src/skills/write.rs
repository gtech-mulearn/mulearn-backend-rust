//! The skill writes, each its `catalog.*` action (Django: Admin) and each in one
//! transaction with its audit row: create (`SkillCreateAPI`), edit
//! (`SkillDetailAPI.put`) and delete (`SkillDetailAPI.delete`).
//!
//! - Errors keep Django's shape: the serializer's errors in `response`
//!   beside the general line "Validation error"; a taken name or code is
//!   Django's sentence. A clash that slips past the check (two creates at
//!   once) is the same sentence, not a 500 (W4-CAT-6).
//! - The code is stored upper-case, as Django's `code.upper()`.
//! - A delete is refused while tasks, projects, job rules or achievement
//!   rules use the skill (W4-CAT-4: Django checked tasks only and cascaded
//!   the project links away).
//! - Each write drops this instance's cached dropdown after it commits.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors, boolean_field};
use platform::permission::Permission;
use platform::time::now_micros;
use platform::user_fields::duplicate_key;
use serde_json::Value;

use super::{ENTITY, Skill, in_use_refusal, item, lock, uses};
use crate::CatalogState;
use crate::trail::{self, About};

/// `name`: `CharField(max_length=75)`.
const NAME: CharSpec = CharSpec::text(75);
/// `code`: `CharField(max_length=20)`.
const CODE: CharSpec = CharSpec::text(20);
/// `description`: `CharField(required=False, allow_blank=True)`, no length.
const DESCRIPTION: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: true, trim: true };
/// `icon`: `CharField(max_length=100, required=False, allow_blank=True)`.
const ICON: CharSpec = CharSpec { max_length: Some(100), allow_null: false, allow_blank: true, trim: true };

/// A valid create or edit body: the fields it sets.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Fields {
    /// `name`.
    pub name: Option<String>,
    /// `code`, as sent (stored upper-case).
    pub code: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// `icon`.
    pub icon: Option<String>,
    /// `is_active`.
    pub is_active: Option<bool>,
}

/// `SkillCreateSerializer` (`create`: name and code required, `is_active`
/// defaults to true) or `SkillUpdateSerializer` (every field optional; a
/// form body without `is_active` sets it false, DRF's unchecked box).
///
/// # Errors
/// The serializer's errors, field by field.
pub fn fields(body: &Body, create: bool) -> Result<Fields, Errors> {
    if let Some(errors) = body.shape_errors() {
        return Err(errors);
    }
    let mut errors = Errors::default();
    let mut text = |key: &str, spec: &CharSpec, required: bool| match body.char(key, spec, required) {
        Ok(v) => v,
        Err(message) => {
            errors.add(key, message);
            None
        }
    };
    let name = text("name", &NAME, create);
    let code = text("code", &CODE, create);
    let description = text("description", &DESCRIPTION, false);
    let icon = text("icon", &ICON, false);
    let is_active = match body.get("is_active") {
        Some(v) => boolean_field(v, false).unwrap_or_else(|message| {
            errors.add("is_active", message);
            None
        }),
        None if create => Some(true),
        None if body.is_form() => Some(false),
        None => None,
    };
    if errors.is_empty() { Ok(Fields { name, code, description, icon, is_active }) } else { Err(errors) }
}

/// Django's answer to invalid fields: "Validation error", the errors in
/// `response`.
fn invalid(errors: Errors) -> ApiError {
    ApiError::BadRequest {
        message: Box::new(Message::general("Validation error")),
        response: Box::new(Value::Object(errors.0)),
    }
}

/// Django's sentence for a name already taken.
fn name_taken(name: &str) -> ApiError {
    ApiError::bad(format!("Skill with name '{name}' already exists"))
}

/// Django's sentence for a code already taken.
fn code_taken(code: &str) -> ApiError {
    ApiError::bad(format!("Skill with code '{code}' already exists"))
}

/// The sentence for a unique-index clash on write, or the error unchanged
/// (W4-CAT-6: Django answered 500).
///
/// ```
/// use catalog::skills::write::clash_field;
/// assert_eq!(clash_field("Duplicate entry 'rust' for key 'skill.uk_skill_name'"), Some("name"));
/// assert_eq!(clash_field("Duplicate entry 'RS' for key 'skill.uk_skill_code'"), Some("code"));
/// assert_eq!(clash_field("Duplicate entry 'x' for key 'PRIMARY'"), None);
/// ```
pub fn clash_field(message: &str) -> Option<&'static str> {
    match duplicate_key(message)? {
        "uk_skill_name" => Some("name"),
        "uk_skill_code" => Some("code"),
        _ => None,
    }
}

/// `err` as the taken-name or taken-code answer when it is that clash.
fn clash(err: sqlx::Error, name: &str, code: &str) -> ApiError {
    let field = err.as_database_error().and_then(|e| clash_field(e.message()));
    match field {
        Some("name") => name_taken(name),
        Some(_) => code_taken(code),
        None => err.into(),
    }
}

/// Whether another skill (not `except`) has this `column` value, compared
/// as the unique index compares it.
async fn taken(
    conn: &mut sqlx::MySqlConnection,
    column: &'static str,
    value: &str,
    except: &str,
) -> sqlx::Result<bool> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM skill WHERE {column} = ? AND id <> ?)");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(value).bind(except).fetch_one(conn).await
}

/// `POST dashboard/skill/create/`.
pub async fn create(
    State(st): State<CatalogState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CatalogCreate).await?;
    let body = Body::parse(&headers, &bytes)?;
    let f = fields(&body, true).map_err(invalid)?;
    let (name, code) = (f.name.unwrap_or_default(), f.code.unwrap_or_default());
    let mut tx = st.core.pool.begin().await?;
    if taken(&mut tx, "name", &name, "").await? {
        return Err(name_taken(&name));
    }
    if taken(&mut tx, "code", &code, "").await? {
        return Err(code_taken(&code));
    }
    let now = now_micros();
    let skill = Skill {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.clone(),
        code: code.to_uppercase(),
        description: Some(f.description.unwrap_or_default()),
        icon: Some(f.icon.unwrap_or_default()),
        is_active: f.is_active,
        created_at: now,
        updated_at: now,
    };
    sqlx::query(
        "INSERT INTO skill (id, name, code, description, icon, is_active, created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&skill.id)
    .bind(&skill.name)
    .bind(&skill.code)
    .bind(&skill.description)
    .bind(&skill.icon)
    .bind(skill.is_active)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|e| clash(e, &name, &code))?;
    let about = About { entity: ENTITY, id: &skill.id };
    trail::record(&mut tx, Action::SkillCreate, user.id(), about, None, Some(skill.editable())).await?;
    tx.commit().await?;
    st.dropdowns.invalidate();
    Ok(envelope::ok_with(&Message::general("Skill created successfully"), &item(&skill)))
}

/// `PUT dashboard/skill/{skill_id}/`: the fields sent; the rest stay.
pub async fn edit(
    State(st): State<CatalogState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CatalogEdit).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let old = lock(&mut tx, &id).await?;
    let f = fields(&body, false).map_err(invalid)?;
    if let Some(name) = &f.name
        && taken(&mut tx, "name", name, &old.id).await?
    {
        return Err(name_taken(name));
    }
    if let Some(code) = &f.code
        && taken(&mut tx, "code", code, &old.id).await?
    {
        return Err(code_taken(code));
    }
    let new = Skill {
        name: f.name.clone().unwrap_or_else(|| old.name.clone()),
        code: f.code.as_deref().map_or_else(|| old.code.clone(), str::to_uppercase),
        description: f.description.or_else(|| old.description.clone()),
        icon: f.icon.or_else(|| old.icon.clone()),
        is_active: f.is_active.or(old.is_active),
        updated_at: now_micros(),
        ..old.clone()
    };
    sqlx::query(
        "UPDATE skill SET name = ?, code = ?, description = ?, icon = ?, is_active = ?, updated_by = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&new.name)
    .bind(&new.code)
    .bind(&new.description)
    .bind(&new.icon)
    .bind(new.is_active)
    .bind(user.id())
    .bind(new.updated_at)
    .bind(&new.id)
    .execute(&mut *tx)
    .await
    .map_err(|e| clash(e, f.name.as_deref().unwrap_or_default(), f.code.as_deref().unwrap_or_default()))?;
    if let Some((before, after)) = trail::changes(&old.editable(), &new.editable()) {
        let about = About { entity: ENTITY, id: &new.id };
        trail::record(&mut tx, Action::SkillUpdate, user.id(), about, Some(before), Some(after)).await?;
    }
    tx.commit().await?;
    st.dropdowns.invalidate();
    Ok(envelope::ok_with(&Message::general("Skill updated successfully"), &item(&new)))
}

/// `DELETE dashboard/skill/{skill_id}/`: refused while anything uses it.
pub async fn remove(State(st): State<CatalogState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CatalogDelete).await?;
    let mut tx = st.core.pool.begin().await?;
    // The row lock makes a new task or project link (each with a foreign
    // key to the skill) wait for this delete.
    let old = lock(&mut tx, &id).await?;
    if let Some(text) = in_use_refusal(&uses(&mut tx, &old.id).await?) {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM skill WHERE id = ?").bind(&old.id).execute(&mut *tx).await?;
    let about = About { entity: ENTITY, id: &old.id };
    trail::record(&mut tx, Action::SkillDelete, user.id(), about, Some(old.editable()), None).await?;
    tx.commit().await?;
    st.dropdowns.invalidate();
    Ok(envelope::ok_message(format!("Skill '{}' deleted successfully", old.name)))
}

/// Field errors as JSON, for the tests.
#[cfg(test)]
fn errors_json(e: Errors) -> Value {
    Value::Object(e.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn json_body(v: Value) -> Body {
        let Value::Object(map) = v else { panic!("a test body is an object") };
        Body::from_json(map)
    }

    #[test]
    fn a_create_needs_name_and_code_and_defaults_to_active() {
        let f = fields(&json_body(json!({"name": " Rust ", "code": "rs"})), true).unwrap();
        assert_eq!(
            f,
            Fields { name: Some("Rust".into()), code: Some("rs".into()), is_active: Some(true), ..Fields::default() }
        );
        let e = fields(&json_body(json!({})), true).unwrap_err();
        assert_eq!(errors_json(e), json!({"name": ["This field is required."], "code": ["This field is required."]}));
    }

    #[test]
    fn every_field_is_checked_as_its_serializer_field() {
        let sent = json!({"name": "x".repeat(76), "code": "", "description": null, "icon": "i".repeat(101), "is_active": "maybe"});
        let e = fields(&json_body(sent), false).unwrap_err();
        assert_eq!(
            errors_json(e),
            json!({
                "name": ["Ensure this field has no more than 75 characters."],
                "code": ["This field may not be blank."],
                "description": ["This field may not be null."],
                "icon": ["Ensure this field has no more than 100 characters."],
                "is_active": ["Must be a valid boolean."],
            })
        );
        let ok = fields(&json_body(json!({"description": "", "icon": "", "is_active": "false"})), false).unwrap();
        assert_eq!((ok.description.as_deref(), ok.icon.as_deref(), ok.is_active), (Some(""), Some(""), Some(false)));
        assert_eq!(fields(&json_body(json!({})), false).unwrap(), Fields::default());
    }

    #[test]
    fn a_body_that_is_not_an_object_is_a_shape_error() {
        let mut h = HeaderMap::new();
        h.insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json"));
        let body = Body::parse(&h, b"[1]").unwrap();
        let e = fields(&body, true).unwrap_err();
        assert_eq!(errors_json(e), json!({"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]}));
    }

    #[test]
    fn a_form_edit_without_the_box_turns_the_skill_off_but_a_form_create_keeps_it_on() {
        let mut h = HeaderMap::new();
        h.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        let body = Body::parse(&h, b"name=Go&code=go").unwrap();
        assert_eq!(fields(&body, false).unwrap().is_active, Some(false));
        assert_eq!(fields(&body, true).unwrap().is_active, Some(true));
    }

    #[test]
    fn the_taken_sentences_are_djangos() {
        let text = |e: ApiError| match e {
            ApiError::BadRequest { message, .. } => message.general[0].clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(text(name_taken("Rust")), json!("Skill with name 'Rust' already exists"));
        assert_eq!(text(code_taken("rs")), json!("Skill with code 'rs' already exists"));
        let ApiError::BadRequest { message, response } = invalid(Errors::default()) else { panic!() };
        assert_eq!((message.general[0].clone(), *response), (json!("Validation error"), json!({})));
    }
}
