//! User lookups shared by the profile routes.
//!
//! Django's `User.objects` hides suspended users; every lookup here does
//! the same. A profile with no settings row counts as private: Django's
//! per-route code crashed on it (500) in three of the four routes.

use platform::{ApiError, ApiResult};
use sqlx::MySqlPool;

/// `WHERE` fragment for users Django's default manager returns.
pub const ACTIVE: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL";

/// The caller's account is suspended or gone (the token check is cached).
pub const NO_USER: &str = "User not found";

/// Failure for an unknown or suspended muid.
pub fn invalid_muid() -> ApiError {
    ApiError::bad("Invalid muid")
}

/// Id of the user behind a public profile.
///
/// Fails with Django's messages: `Invalid muid` for an unknown muid,
/// `Private Profile` when the owner has not made the profile public.
pub async fn public_user_id(pool: &MySqlPool, muid: &str) -> ApiResult<String> {
    let row: Option<(String, Option<bool>)> = sqlx::query_as(
        "SELECT u.id, s.is_public FROM `user` u
         LEFT JOIN user_settings s ON s.user_id = u.id
         WHERE u.muid = ? AND u.suspended_at IS NULL AND u.suspended_by IS NULL
         ORDER BY s.id LIMIT 1",
    )
    .bind(muid)
    .fetch_optional(pool)
    .await?;
    match row {
        None => Err(invalid_muid()),
        Some((_, public)) if public != Some(true) => Err(ApiError::bad("Private Profile")),
        Some((id, _)) => Ok(id),
    }
}

/// One role link of a user, oldest first.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RoleLink {
    /// `role.title`.
    pub title: String,
    /// `user_role_link.verified`.
    pub verified: bool,
    /// `user_role_link.is_active`.
    pub is_active: bool,
}

/// Every role link of a user (verified or not), oldest first.
pub async fn role_links(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Vec<RoleLink>> {
    sqlx::query_as(
        "SELECT r.title, l.verified, l.is_active FROM user_role_link l
         JOIN role r ON r.id = l.role_id
         WHERE l.user_id = ?
         ORDER BY l.created_at, l.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}
