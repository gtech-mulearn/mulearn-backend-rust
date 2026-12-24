//! A college's public face: its social links (`CampusSocialLinkAPI`) and its showcase (`CampusShowcaseAPI`,
//! [`showcase`]), in `api/dashboard/campus/campus_views.py`, under `/api/v1/dashboard/campus/`.
//!
//! | Route | Methods | Access |
//! |---|---|---|
//! | `social-links/` | PUT | `campus.manage` ([`staff::manage`]) |
//! | `social-links/<link_id>/` | DELETE | `campus.manage` |
//! | `showcase/` | GET | staff read ([`staff::read`]) |
//! | `showcase/` | PATCH | `campus.manage` |
//!
//! Django routed DELETE to the list path and PUT to the item path too, and answered each with a 500; those
//! are not served (405, W3-CMP-1).
//!
//! `PUT` saves one link per platform with one `INSERT … ON DUPLICATE KEY UPDATE` on the college and platform
//! key (Django read, then created, so two saves at once could hit the key and answer 500, W3-CMP-16). The
//! url must be an `http(s)` link ([`crate::fields::url`]). Errors go in `message`, as Django sent them.
//! Each write locks the caller's row first (400 [`NO_USER`] for an account suspended or erased meanwhile).

pub mod showcase;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{delete, get, put};
use platform::auth::AuthUser;
use platform::db::{self, NO_USER};
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, CharSpec, Errors, REQUIRED};
use platform::time::now_micros;
use sqlx::{MySql, Transaction};

use crate::CampusState;
use crate::fields;
use crate::staff::{self, NoCollege, prefix};

/// `social-links/`.
pub const LINKS_PATH: &str = concat!(prefix!(), "social-links/");
/// `social-links/<link_id>/`.
pub const LINK_PATH: &str = concat!(prefix!(), "social-links/{link_id}/");
/// `showcase/`.
pub const SHOWCASE_PATH: &str = concat!(prefix!(), "showcase/");

/// The platforms a link may name (`SocialPlatformType`), in Django's order.
pub const PLATFORMS: [&str; 9] =
    ["instagram", "linkedin", "twitter", "facebook", "youtube", "discord", "github", "website", "other"];
/// The PUT body's keys.
pub const KEYS: [&str; 2] = ["platform", "url"];
/// `platform`'s `max_length`.
pub const PLATFORM_MAX: usize = 30;
/// `url`'s `max_length`.
pub const URL_MAX: usize = 500;
/// Django's answer to a PUT.
pub const SAVED: &str = "Social link saved successfully";
/// Django's answer to a DELETE.
pub const DELETED: &str = "Social link deleted successfully";
/// A link id that is not one of the college's.
pub const NOT_FOUND: &str = "Social link not found";

/// The social-link and showcase routes; only the combinations Django could answer.
pub fn router() -> Router<CampusState> {
    Router::new()
        .route(LINKS_PATH, put(save))
        .route(LINK_PATH, delete(remove))
        .route(SHOWCASE_PATH, get(showcase::read).patch(showcase::write))
}

/// `validate_platform`'s refusal.
///
/// ```
/// assert!(campus::social::bad_platform().ends_with("github, website, other"));
/// ```
pub fn bad_platform() -> String {
    format!("Invalid platform. Must be one of: {}", PLATFORMS.join(", "))
}

/// The PUT body as `(platform, url)`.
///
/// ```
/// use campus::social::link_form;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// let ok = link_form(&body(json!({"platform": " github ", "url": "https://github.com/x"})));
/// assert_eq!(ok, Ok(("github".into(), "https://github.com/x".into())));
/// assert!(link_form(&body(json!({"platform": "GitHub", "url": "https://github.com/x"}))).is_err());
/// ```
///
/// # Errors
/// The field errors, in DRF's order, or only the unknown keys.
pub fn link_form(body: &Body) -> Result<(String, String), Errors> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&KEYS)) {
        return Err(e);
    }
    let mut e = Errors::default();
    let platform = match body.char("platform", &CharSpec::text(PLATFORM_MAX), true) {
        Ok(Some(p)) if PLATFORMS.contains(&p.as_str()) => Some(p),
        Ok(_) => {
            e.add("platform", bad_platform());
            None
        }
        Err(m) => {
            e.add("platform", m);
            None
        }
    };
    let url = match body.get("url").map(|v| fields::url(v, URL_MAX, false, false)) {
        None => {
            e.add("url", REQUIRED);
            None
        }
        Some(Err(messages)) => {
            for m in messages {
                e.add("url", m);
            }
            None
        }
        Some(Ok(url)) => url,
    };
    match (platform, url) {
        (Some(p), Some(u)) if e.is_empty() => Ok((p, u)),
        _ => Err(e),
    }
}

/// Begins a write: the caller's row locked, refused when their account went.
async fn begin(st: &CampusState, user: &AuthUser) -> ApiResult<Transaction<'static, MySql>> {
    let mut tx = st.core.pool.begin().await?;
    if !db::lock_user(&mut tx, user.id()).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    Ok(tx)
}

/// `PUT social-links/`.
///
/// # Errors
/// The gate's refusal, the body's errors, or a failed query.
pub async fn save(
    State(st): State<CampusState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let org = staff::manage(&st, &user, NoCollege::Have).await?;
    let body = Body::parse(&headers, &bytes)?;
    let (platform, url) = link_form(&body).map_err(Errors::into_message_error)?;
    let mut tx = begin(&st, &user).await?;
    let now = now_micros();
    sqlx::query(
        "INSERT INTO campus_social_link (id, org_id, platform, url, created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE url = VALUES(url), updated_by = VALUES(updated_by), updated_at = VALUES(updated_at)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&org)
    .bind(&platform)
    .bind(&url)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(envelope::ok_message(SAVED))
}

/// `DELETE social-links/<link_id>/`.
///
/// # Errors
/// The gate's refusal, an unknown link, or a failed query.
pub async fn remove(State(st): State<CampusState>, user: AuthUser, Path(link_id): Path<String>) -> ApiResult<Response> {
    let org = staff::manage(&st, &user, NoCollege::Have).await?;
    let mut tx = begin(&st, &user).await?;
    let done = sqlx::query("DELETE FROM campus_social_link WHERE id = ? AND org_id = ?")
        .bind(&link_id)
        .bind(&org)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::bad(NOT_FOUND));
    }
    tx.commit().await?;
    Ok(envelope::ok_message(DELETED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn errors(v: Value) -> Value {
        let Value::Object(map) = v else { panic!("not an object") };
        Value::Object(link_form(&Body::from_json(map)).unwrap_err().0)
    }

    #[test]
    fn every_field_reports_in_order() {
        assert_eq!(errors(json!({})), json!({"platform": [REQUIRED], "url": [REQUIRED]}));
        assert_eq!(
            errors(json!({"platform": "myspace", "url": "nope"})),
            json!({"platform": [bad_platform()], "url": [platform::form::INVALID_URL]})
        );
        assert_eq!(
            errors(json!({"platform": null, "url": ""})),
            json!({"platform": [platform::form::NULL], "url": [platform::form::BLANK]})
        );
        let long = "x".repeat(PLATFORM_MAX + 1);
        assert_eq!(
            errors(json!({"platform": long, "url": "https://x.org"}))["platform"][0],
            "Ensure this field has no more than 30 characters."
        );
    }

    #[test]
    fn other_keys_answer_alone() {
        assert_eq!(errors(json!({"platform": 1, "id": "x"})), json!({"id": ["Unknown field."]}));
    }

    #[test]
    fn every_platform_is_django_value() {
        assert_eq!(PLATFORMS.len(), 9);
        assert!(bad_platform().starts_with("Invalid platform. Must be one of: instagram, linkedin, twitter"));
    }
}
