//! `""` (GET, PATCH), `change-password/` (POST) and `share-user-profile/` (PUT).
//!
//! Account deletion (`DELETE ""`) is the `accounts` crate's
//! (`accounts::delete`).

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

/// The newest college membership's department id and title and graduation
/// year.
type College = (Option<String>, Option<String>, Option<String>);

/// The edit form's `department` and `graduation_year` from the newest
/// college membership (Django PR #3494): an empty year shows as none
/// (`graduation_year or None`).
fn college_fields(college: Option<College>) -> (Value, Option<String>) {
    let Some((id, title, year)) = college else { return (Value::Null, None) };
    let department = id.map_or(Value::Null, |id| json!({"id": id, "title": title}));
    (department, year.filter(|y| !y.is_empty()))
}

/// The edit form's data, or `None` for an unknown user.
async fn edit_view(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Option<Value>> {
    let row = sqlx::query_as::<_, EditRow>(concat!(
        "SELECT u.full_name, u.email, u.mobile, u.gender, u.dob,
                d.id AS district_id, d.name AS district_name, s.id AS state_id, s.name AS state_name,
                c.id AS country_id, c.name AS country_name
         FROM `user` u
         LEFT JOIN district d ON d.id = u.district_id
         LEFT JOIN zone z ON z.id = d.zone_id
         LEFT JOIN state s ON s.id = z.state_id
         LEFT JOIN country c ON c.id = s.country_id
         WHERE u.id = ? AND ",
        platform::active_user!()
    ))
    .bind(user_id)
    .fetch_optional(pool);
    let communities = sqlx::query_scalar::<_, String>(
        "SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type = 'Community' ORDER BY l.created_at, l.id",
    )
    .bind(user_id)
    .fetch_all(pool);
    let college = sqlx::query_as::<_, College>(
        "SELECT dep.id, dep.title, l.graduation_year FROM user_organization_link l
         JOIN organization o ON o.id = l.org_id
         LEFT JOIN department dep ON dep.id = l.department_id
         WHERE l.user_id = ? AND o.org_type = 'College' ORDER BY l.created_at DESC, l.id DESC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool);
    let (row, communities, college) = tokio::try_join!(row, communities, college)?;
    let Some(r) = row else { return Ok(None) };
    let district = r.district_id.map(|id| {
        json!({
            "id": id,
            "name": r.district_name,
            "state": {"id": r.state_id, "name": r.state_name, "country": {"id": r.country_id, "name": r.country_name}},
        })
    });
    let (department, graduation_year) = college_fields(college);
    Ok(Some(json!({
        "full_name": r.full_name,
        "email": r.email,
        "mobile": r.mobile,
        "gender": r.gender,
        "dob": r.dob.map(|d| d.format("%Y-%m-%d").to_string()),
        "graduation_year": graduation_year,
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
/// The new password needs at least [`password::MIN_PASSWORD_CHARS`] characters and must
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
    if let Some(problem) = new.as_deref().and_then(password::new_password_problem) {
        errors.add("password", problem);
    }
    let (Some(current), Some(new), true) = (current, new, errors.is_empty()) else {
        return Err(errors.into_response_error());
    };
    let pool = &st.core.pool;
    let stored: Option<(Option<String>,)> =
        sqlx::query_as(concat!("SELECT u.password FROM `user` u WHERE u.id = ? AND ", platform::active_user!()))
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

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::college_fields;

    #[test]
    fn the_form_shows_the_newest_links_department_and_year() {
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(college_fields(None), (Value::Null, None), "no college");
        let full = college_fields(Some((some("d1"), some("CSE"), some("2030"))));
        assert_eq!(full, (json!({"id": "d1", "title": "CSE"}), some("2030")));
        assert_eq!(college_fields(Some((None, None, some("")))), (Value::Null, None), "an empty year is none");
        assert_eq!(college_fields(Some((None, None, some(" ")))).1, some(" "), "Python's `or` keeps a space");
    }
}
