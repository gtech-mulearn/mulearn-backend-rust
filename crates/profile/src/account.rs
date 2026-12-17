//! `""` (GET, PATCH), `change-password/` (POST) and `share-user-profile/` (PUT).
//!
//! Account deletion (`DELETE ""`) stays on Django: the user row is referenced
//! by 63 foreign keys whose actions Django applies in Python, so a SQL delete
//! would fail for anyone who ever created a row.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDate;
use platform::auth::AuthUser;
use platform::form::{Body, CharSpec, Errors, boolean_field, char_field};
use platform::{ApiError, ApiResult, envelope, password};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::ProfileState;

mod edit;

pub use edit::edit_patch;

#[derive(sqlx::FromRow)]
struct EditRow {
    full_name: String,
    email: String,
    mobile: Option<String>,
    gender: Option<String>,
    dob: Option<NaiveDate>,
    district_id: Option<String>,
    district_name: Option<String>,
    state_id: Option<String>,
    state_name: Option<String>,
    country_id: Option<String>,
    country_name: Option<String>,
}

/// The edit form's data, or `None` for an unknown user.
async fn edit_view(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Option<Value>> {
    let row = sqlx::query_as::<_, EditRow>(
        "SELECT u.full_name, u.email, u.mobile, u.gender, u.dob,
                d.id AS district_id, d.name AS district_name, s.id AS state_id, s.name AS state_name,
                c.id AS country_id, c.name AS country_name
         FROM `user` u
         LEFT JOIN district d ON d.id = u.district_id
         LEFT JOIN zone z ON z.id = d.zone_id
         LEFT JOIN state s ON s.id = z.state_id
         LEFT JOIN country c ON c.id = s.country_id
         WHERE u.id = ? AND u.suspended_at IS NULL AND u.suspended_by IS NULL",
    )
    .bind(user_id)
    .fetch_optional(pool);
    let communities = sqlx::query_scalar::<_, String>(
        "SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type = 'Community' ORDER BY l.created_at, l.id",
    )
    .bind(user_id)
    .fetch_all(pool);
    let department = sqlx::query_as::<_, (Option<String>, Option<String>)>(
        "SELECT dep.id, dep.title FROM user_organization_link l
         JOIN organization o ON o.id = l.org_id
         LEFT JOIN department dep ON dep.id = l.department_id
         WHERE l.user_id = ? AND o.org_type = 'College' ORDER BY l.id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool);
    let (row, communities, department) = tokio::try_join!(row, communities, department)?;
    let Some(r) = row else { return Ok(None) };
    let district = r.district_id.map(|id| {
        json!({
            "id": id,
            "name": r.district_name,
            "state": {"id": r.state_id, "name": r.state_name, "country": {"id": r.country_id, "name": r.country_name}},
        })
    });
    let department = match department {
        Some((Some(id), title)) => json!({"id": id, "title": title}),
        _ => Value::Null,
    };
    Ok(Some(json!({
        "full_name": r.full_name,
        "email": r.email,
        "mobile": r.mobile,
        "gender": r.gender,
        "dob": r.dob.map(|d| d.format("%Y-%m-%d").to_string()),
        "communities": communities,
        "district": district,
        "department": department,
    })))
}

/// `GET ""`: the caller's editable profile.
pub async fn edit_get(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    let view = edit_view(&st.core.pool, user.id()).await?.ok_or_else(|| ApiError::bad("User Not Exists"))?;
    Ok(envelope::ok(&view))
}

/// `POST change-password/`: checks the current password and stores the new one.
///
/// Passwords are not trimmed (ADR 0014). Login never trims, so the new
/// password is stored exactly as typed. The current password is checked as
/// typed first, then trimmed: Django's form trimmed both fields, so accounts
/// whose hash was made from a trimmed value can still change their password.
/// The new password needs at least [`MIN_PASSWORD_CHARS`] characters and must
/// not be only whitespace; the dashboard and the app already require 8.
pub async fn change_password(
    State(st): State<ProfileState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    let mut errors = Errors::default();
    let mut field = |name: &str| match body.get(name) {
        None => {
            errors.add(name, platform::form::REQUIRED);
            None
        }
        Some(v) => char_field(v, &CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: false })
            .map_err(|m| errors.add(name, m))
            .ok()
            .flatten(),
    };
    let current = field("current_password");
    let new = field("password");
    if let Some(problem) = new.as_deref().and_then(new_password_problem) {
        errors.add("password", problem);
    }
    let (Some(current), Some(new), true) = (current, new, errors.is_empty()) else {
        return Err(errors.into_response_error());
    };
    let pool = &st.core.pool;
    let stored: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT password FROM `user` u WHERE u.id = ? AND u.suspended_at IS NULL AND u.suspended_by IS NULL",
    )
    .bind(user.id())
    .fetch_optional(pool)
    .await?;
    let Some((stored,)) = stored else { return Err(ApiError::bad("No user data available")) };
    let ok = match stored {
        Some(hash) => current_password_matches(current, hash).await,
        None => false,
    };
    if !ok {
        return Err(ApiError::bad("Current Password is incorrect"));
    }
    let hash = password::make_async(new).await.map_err(ApiError::internal)?;
    sqlx::query("UPDATE `user` SET password = ? WHERE id = ?").bind(hash).bind(user.id()).execute(pool).await?;
    Ok(envelope::ok_message("New Password Saved Successfully"))
}

/// Shortest new password accepted, in characters (the clients' rule).
pub const MIN_PASSWORD_CHARS: usize = 8;

/// Why a new password is refused, in DRF's words, or `None` when it is fine.
///
/// ```
/// use profile::account::new_password_problem;
/// assert_eq!(new_password_problem("short"), Some("Ensure this field has at least 8 characters.".to_owned()));
/// assert_eq!(new_password_problem("         "), Some("This field may not be blank.".to_owned()));
/// assert_eq!(new_password_problem(" pass word "), None);
/// ```
#[must_use]
pub fn new_password_problem(new: &str) -> Option<String> {
    if new.trim().is_empty() {
        return Some(platform::form::BLANK.to_owned());
    }
    (new.chars().count() < MIN_PASSWORD_CHARS)
        .then(|| format!("Ensure this field has at least {MIN_PASSWORD_CHARS} characters."))
}

/// The current password as typed, or else trimmed (hashes Django made from a
/// trimmed value still match).
async fn current_password_matches(current: String, hash: String) -> bool {
    let trimmed = current.trim().to_owned();
    if password::check_async(current.clone(), hash.clone()).await {
        return true;
    }
    trimmed != current && !trimmed.is_empty() && password::check_async(trimmed, hash).await
}

/// `PUT share-user-profile/`: makes the profile public or private.
pub async fn share(
    State(st): State<ProfileState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    let pool = &st.core.pool;
    let current: Option<(String, bool)> =
        sqlx::query_as("SELECT id, is_public FROM user_settings WHERE user_id = ? ORDER BY id LIMIT 1")
            .bind(user.id())
            .fetch_optional(pool)
            .await?;
    let Some((settings_id, was_public)) = current else { return Err(ApiError::bad("No data available")) };
    if let Some(e) = body.shape_error() {
        return Err(e);
    }
    // DRF reads a missing checkbox in form data as false.
    let given = match body.get("is_public") {
        Some(v) => Some(boolean_field(v, false)),
        None if body.is_form() => Some(Ok(Some(false))),
        None => None,
    };
    let is_public = match given {
        None => was_public,
        Some(Ok(v)) => v.unwrap_or(was_public),
        Some(Err(msg)) => {
            let mut e = Errors::default();
            e.add("is_public", msg);
            return Err(e.into_message_error());
        }
    };
    sqlx::query("UPDATE user_settings SET is_public = ?, updated_by = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(is_public)
        .bind(user.id())
        .bind(&settings_id)
        .execute(pool)
        .await?;
    Ok(envelope::ok_message(if is_public {
        "Unleash your vibe, share your profile!"
    } else {
        "Embrace privacy, safeguard your profile."
    }))
}
