//! `userterm-approved/{muid}/` (GET, POST; Django's `UsertermAPI`) and
//! `user-preferences/` (GET; `UserPreferencesAPI.get`), for the caller.
//!
//! - `userterm-approved/`: only the caller's own muid (the token's), else
//!   403 "You can only manage your own user terms.". POST approves the
//!   terms; GET says whether they are approved. Messages are in `response`,
//!   as in Django. W2-REG-11: Django's POST saved the whole settings row
//!   (a lost update of every other column written meanwhile) and its GET
//!   answered 400 for terms not yet approved; here POST sets the one column
//!   and GET answers 200 either way.
//! - `user-preferences/`: `{domains, endgoals, orgs: [{id, name}]}`, the
//!   caller's domains and end goals in id order and the colleges, companies
//!   and schools they are linked to, oldest link first. `PATCH` answers 405
//!   (W2-REG-1: Django's crashed on every call).

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::{ApiError, ApiResult, envelope};
use serde_json::json;
use sqlx::MySqlPool;

use crate::ProfileState;

/// The 403 text for another user's muid (Django's).
pub const NOT_YOURS: &str = "You can only manage your own user terms.";
/// No active user has the muid (Django's).
pub const NO_SUCH_USER: &str = "The user does not exist";
/// The user has no settings row (Django's).
pub const NO_SETTINGS: &str = "The user settings don't exist";

/// The caller's first settings row and its terms flag, after the muid
/// checks: the muid must be the token's and its user active.
async fn own_settings(pool: &MySqlPool, user: &AuthUser, muid: &str) -> ApiResult<(String, bool)> {
    if user.0.muid.as_deref() != Some(muid) {
        return Err(ApiError::Forbidden(NOT_YOURS.to_owned()));
    }
    let row: Option<(String, Option<String>, Option<bool>)> = sqlx::query_as(concat!(
        "SELECT u.id, s.id, s.is_userterms_approved FROM `user` u LEFT JOIN user_settings s ON s.user_id = u.id
         WHERE u.muid = ? AND ",
        platform::active_user!(),
        " ORDER BY s.id LIMIT 1"
    ))
    .bind(muid)
    .fetch_optional(pool)
    .await?;
    match row {
        None => Err(ApiError::bad_response(json!(NO_SUCH_USER))),
        Some((_, None, _)) => Err(ApiError::bad_response(json!(NO_SETTINGS))),
        Some((_, Some(id), approved)) => Ok((id, approved == Some(true))),
    }
}

/// `POST userterm-approved/{muid}/`.
pub async fn approve(State(st): State<ProfileState>, user: AuthUser, Path(muid): Path<String>) -> ApiResult<Response> {
    let (settings_id, _) = own_settings(&st.core.pool, &user, &muid).await?;
    sqlx::query("UPDATE user_settings SET is_userterms_approved = 1 WHERE id = ?")
        .bind(&settings_id)
        .execute(&st.core.pool)
        .await?;
    Ok(envelope::ok(&json!({"message": "User terms have been successfully approved."})))
}

/// `GET userterm-approved/{muid}/`.
pub async fn status(State(st): State<ProfileState>, user: AuthUser, Path(muid): Path<String>) -> ApiResult<Response> {
    let (_, approved) = own_settings(&st.core.pool, &user, &muid).await?;
    let message = if approved { "User terms are approved." } else { "User terms are not approved." };
    Ok(envelope::ok(&json!({ "message": message })))
}

/// `GET user-preferences/`.
pub async fn preferences(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let orgs = sqlx::query_as::<_, (String, String)>(
        "SELECT o.id, o.title FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type IN ('College', 'Company', 'School') ORDER BY l.created_at, l.id",
    )
    .bind(user.id())
    .fetch_all(pool);
    let (orgs, (domains, endgoals)) = tokio::try_join!(async { orgs.await.map_err(ApiError::from) }, async {
        ::users::info::domains_and_goals(pool, user.id()).await.map_err(ApiError::from)
    },)?;
    let orgs: Vec<_> = orgs.into_iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    Ok(envelope::ok(&json!({"domains": domains, "endgoals": endgoals, "orgs": orgs})))
}
