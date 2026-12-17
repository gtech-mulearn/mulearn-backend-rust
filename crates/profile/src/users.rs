//! User lookups shared by the profile routes.
//!
//! Django's `User.objects` hides suspended users; every lookup here does
//! the same. A profile with no settings row counts as private: Django's
//! per-route code crashed on it (500) in three of the four routes.

use platform::{ApiError, ApiResult};
use sqlx::{MySql, MySqlPool, Transaction};

/// `WHERE` fragment for users Django's default manager returns.
pub const ACTIVE: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL";

/// Locks the user's row until `tx` ends.
///
/// Every profile write takes this lock first, so two writes by one user
/// queue instead of deadlocking on the link tables they both rewrite (a
/// double-clicked save gave MySQL error 1213 and a 500 under load).
pub async fn lock(tx: &mut Transaction<'_, MySql>, user_id: &str) -> sqlx::Result<()> {
    sqlx::query("SELECT id FROM `user` WHERE id = ? FOR UPDATE").bind(user_id).fetch_optional(&mut **tx).await?;
    Ok(())
}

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

/// Level order of the user's level, if any (decides the IG limit).
pub async fn level_order(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Option<i32>> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT lv.level_order FROM user_lvl_link l JOIN level lv ON lv.id = l.level_id
         WHERE l.user_id = ? ORDER BY l.id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(o,)| o))
}

/// How many learner interest groups a user at `level_order` may pick:
/// 3, or 6 from level 5.
///
/// ```
/// assert_eq!(profile::users::max_interest_groups(None), 3);
/// assert_eq!(profile::users::max_interest_groups(Some(4)), 3);
/// assert_eq!(profile::users::max_interest_groups(Some(5)), 6);
/// ```
pub fn max_interest_groups(level_order: Option<i32>) -> u8 {
    if level_order.is_some_and(|o| o >= 5) { 6 } else { 3 }
}
