//! `PATCH ""`: edits name, email, mobile, gender, birth date, district and
//! communities, with DRF's validation order and messages.
//!
//! Fixes over Django:
//! - `communities` must name Community organizations. Django linked any
//!   organization id, verified, so a user could make themselves a verified
//!   member of any college or company.
//! - email and mobile uniqueness also counts suspended accounts (the unique
//!   index does), so a clash is a 400, not a 500 from the index.
//! - an empty mobile is stored as `NULL`: two empty strings break the
//!   unique index.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDate;
use platform::auth::AuthUser;
use platform::form::{Body, CharSpec, Errors, char_field, date_field, email_ok};
use platform::sql::marks;
use platform::{ApiError, ApiResult, envelope};
use serde_json::Value;
use sqlx::MySqlPool;

use crate::ProfileState;

/// Accepted `gender` values.
pub const GENDERS: [&str; 4] = ["Male", "Female", "Other", "Prefer not to say"];

/// Validated changes; `None` = field not sent, `Some(None)` = set to null.
#[derive(Debug, Default, PartialEq)]
#[expect(clippy::option_option, reason = "PATCH needs three states: absent, null, value")]
pub struct Changes {
    full_name: Option<String>,
    email: Option<String>,
    mobile: Option<Option<String>>,
    communities: Option<Vec<String>>,
    gender: Option<Option<String>>,
    dob: Option<Option<NaiveDate>>,
    district: Option<Option<String>>,
}

fn py_display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Null => "None".into(),
        other => other.to_string(),
    }
}

fn py_type(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "bool",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
        _ => "str",
    }
}

async fn taken(pool: &MySqlPool, column: &str, value: &str, user_id: &str) -> sqlx::Result<bool> {
    let sql = format!("SELECT 1 FROM `user` WHERE {column} = ? AND id <> ? LIMIT 1");
    let hit: Option<(i32,)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(value).bind(user_id).fetch_optional(pool).await?;
    Ok(hit.is_some())
}

/// The gender value, or DRF's choice error.
fn gender(v: &Value) -> Result<Option<String>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(Some(String::new())),
        _ => {
            let shown = py_display(v);
            if GENDERS.contains(&shown.as_str()) && v.is_string() {
                Ok(Some(shown))
            } else {
                Err(format!("\"{shown}\" is not a valid choice."))
            }
        }
    }
}

async fn email(pool: &MySqlPool, user_id: &str, v: &Value, errors: &mut Errors) -> sqlx::Result<Option<String>> {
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
        errors.add("email", "user with this email already exists.");
    }
    if value.chars().count() > 200 {
        errors.add("email", "Ensure this field has no more than 200 characters.");
    }
    if !email_ok(&value) {
        errors.add("email", "Enter a valid email address.");
    }
    Ok((errors.0.len() == before).then_some(value))
}

async fn mobile(
    pool: &MySqlPool,
    user_id: &str,
    v: &Value,
    errors: &mut Errors,
) -> sqlx::Result<Option<Option<String>>> {
    let value = match char_field(v, &CharSpec { max_length: None, ..CharSpec::optional(0) }) {
        Ok(value) => value.filter(|s| !s.is_empty()),
        Err(m) => {
            errors.add("mobile", m);
            return Ok(None);
        }
    };
    let Some(value) = value else { return Ok(Some(None)) };
    let before = errors.0.len();
    if taken(pool, "mobile", &value, user_id).await? {
        errors.add("mobile", "user with this mobile already exists.");
    }
    if value.chars().count() > 15 {
        errors.add("mobile", "Ensure this field has no more than 15 characters.");
    }
    Ok((errors.0.len() == before).then_some(Some(value)))
}

async fn communities(pool: &MySqlPool, body: &Body, errors: &mut Errors) -> sqlx::Result<Option<Vec<String>>> {
    let items = match body.list("communities") {
        None => return Ok(None),
        Some(Err(m)) => {
            errors.add("communities", m);
            return Ok(None);
        }
        Some(Ok(items)) => items,
    };
    let mut ids: Vec<String> = Vec::new();
    for item in items {
        let Value::String(id) = item else {
            errors.add("communities", "One or more communities are invalid");
            return Ok(None);
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if !ids.is_empty() {
        let list = marks(ids.len());
        let sql = format!("SELECT COUNT(*) FROM organization WHERE org_type = 'Community' AND id IN ({list})");
        let mut q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql));
        for id in &ids {
            q = q.bind(id);
        }
        if q.fetch_one(pool).await? != ids.len() as i64 {
            errors.add("communities", "One or more communities are invalid");
            return Ok(None);
        }
    }
    Ok(Some(ids))
}

async fn district(pool: &MySqlPool, v: &Value, errors: &mut Errors) -> sqlx::Result<Option<Option<String>>> {
    let id = match v {
        Value::Null => return Ok(Some(None)),
        Value::String(_) | Value::Number(_) => py_display(v),
        other => {
            errors.add("district_id", format!("Incorrect type. Expected pk value, received {}.", py_type(other)));
            return Ok(None);
        }
    };
    let found: Option<(String,)> =
        sqlx::query_as("SELECT id FROM district WHERE id = ?").bind(&id).fetch_optional(pool).await?;
    if let Some((real,)) = found {
        return Ok(Some(Some(real)));
    }
    errors.add("district_id", format!("Invalid pk \"{id}\" - object does not exist."));
    Ok(None)
}

/// Validates every sent field (unknown fields are ignored).
async fn validate(pool: &MySqlPool, user_id: &str, body: &Body) -> Result<Changes, ApiError> {
    let mut errors = Errors::default();
    let mut c = Changes::default();
    if let Some(v) = body.get("full_name") {
        match char_field(v, &CharSpec::text(150)) {
            Ok(name) => c.full_name = name,
            Err(m) => errors.add("full_name", m),
        }
    }
    if let Some(v) = body.get("email") {
        c.email = email(pool, user_id, v, &mut errors).await?;
    }
    if let Some(v) = body.get("mobile") {
        c.mobile = mobile(pool, user_id, v, &mut errors).await?;
    }
    c.communities = communities(pool, body, &mut errors).await?;
    if let Some(v) = body.get("gender") {
        match gender(v) {
            Ok(g) => c.gender = Some(g),
            Err(m) => errors.add("gender", m),
        }
    }
    if let Some(v) = body.get("dob") {
        match date_field(v) {
            Ok(d) => c.dob = Some(d),
            Err(m) => errors.add("dob", m),
        }
    }
    if let Some(v) = body.get("district_id") {
        c.district = district(pool, v, &mut errors).await?;
    }
    if errors.is_empty() { Ok(c) } else { Err(errors.into_response_error()) }
}

/// A unique-index clash that slipped past validation (a concurrent edit).
fn clash(err: &sqlx::Error) -> Option<ApiError> {
    let msg = err.as_database_error()?.message();
    if !msg.contains("Duplicate entry") {
        return None;
    }
    let field = ["email", "mobile"].into_iter().find(|f| msg.contains(f))?;
    let mut e = Errors::default();
    e.add(field, format!("user with this {field} already exists."));
    Some(e.into_response_error())
}

async fn apply(pool: &MySqlPool, user_id: &str, c: Changes) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    platform::db::lock_user(&mut tx, user_id).await?;
    if let Some(ids) = &c.communities {
        sqlx::query(
            "DELETE l FROM user_organization_link l JOIN organization o ON o.id = l.org_id
             WHERE l.user_id = ? AND o.org_type = 'Community'",
        )
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
        for org in ids {
            sqlx::query(
                "INSERT INTO user_organization_link (id, user_id, org_id, created_by, created_at, verified, is_alumni)
                 VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), 1, 0)",
            )
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(user_id)
            .bind(org)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        }
    }
    let mut sets: Vec<&str> = Vec::new();
    let mut vals: Vec<Option<String>> = Vec::new();
    let mut put = |col: &'static str, v: Option<String>| {
        sets.push(col);
        vals.push(v);
    };
    if let Some(v) = c.full_name {
        put("full_name = ?", Some(v));
    }
    if let Some(v) = c.email {
        put("email = ?", Some(v));
    }
    if let Some(v) = c.mobile {
        put("mobile = ?", v);
    }
    if let Some(v) = c.gender {
        put("gender = ?", v);
    }
    if let Some(v) = c.dob {
        put("dob = ?", v.map(|d| d.format("%Y-%m-%d").to_string()));
    }
    if let Some(v) = c.district {
        put("district_id = ?", v);
    }
    if !sets.is_empty() {
        let sql = format!("UPDATE `user` SET {} WHERE id = ?", sets.join(", "));
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for v in vals {
            q = q.bind(v);
        }
        q.bind(user_id).execute(&mut *tx).await?;
    }
    tx.commit().await
}

/// `PATCH ""`: partial update; answers with the edited profile.
pub async fn edit_patch(
    State(st): State<ProfileState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    let pool = &st.core.pool;
    let exists: Option<(i32,)> =
        sqlx::query_as("SELECT 1 FROM `user` u WHERE u.id = ? AND u.suspended_at IS NULL AND u.suspended_by IS NULL")
            .bind(user.id())
            .fetch_optional(pool)
            .await?;
    if exists.is_none() {
        return Err(ApiError::bad("User Not Exists"));
    }
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let changes = validate(pool, user.id(), &body).await?;
    if let Err(e) = apply(pool, user.id(), changes).await {
        return Err(clash(&e).unwrap_or_else(|| ApiError::from(e)));
    }
    st.core.webhooks.general_update("user-name", "update", &[user.id()]);
    let view = super::edit_view(pool, user.id()).await?.ok_or_else(|| ApiError::bad("User Not Exists"))?;
    Ok(envelope::ok(&view))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gender_choices() {
        assert_eq!(gender(&json!("Male")), Ok(Some("Male".into())));
        assert_eq!(gender(&json!("")), Ok(Some(String::new())));
        assert_eq!(gender(&json!(null)), Ok(None));
        assert_eq!(gender(&json!("male")), Err("\"male\" is not a valid choice.".into()));
        assert_eq!(gender(&json!(true)), Err("\"True\" is not a valid choice.".into()));
    }

    #[test]
    fn python_names() {
        assert_eq!(py_type(&json!([1])), "list");
        assert_eq!(py_type(&json!({})), "dict");
        assert_eq!(py_display(&json!(5)), "5");
        assert_eq!(py_display(&json!(null)), "None");
    }
}
