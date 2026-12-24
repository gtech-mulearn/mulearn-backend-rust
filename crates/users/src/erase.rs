//! Account erasure as a soft delete ([ADR 0012](../../../docs/adr/0012-account-deletion-is-soft-delete.md)):
//! the `user` row is never deleted, so no one else's data cascades away and
//! no audit column is rewritten.
//!
//! In the caller's transaction: the account is suspended and marked
//! deleted (both pointing at the account itself, whose foreign keys cascade),
//! its profile turns private, its Discord id is freed and its push devices
//! go. After the commit its pictures are hidden. A purge job anonymises the
//! row after the 30-day grace period.

use chrono::NaiveDateTime;
use platform::media::{MediaStore, Picture};
use sqlx::MySqlConnection;

/// Erases `user_id` at `now`; whether an active account was there.
///
/// # Errors
/// A failed query.
pub async fn erase(conn: &mut MySqlConnection, user_id: &str, now: NaiveDateTime) -> sqlx::Result<bool> {
    let done = sqlx::query(
        "UPDATE `user` SET suspended_at = ?, suspended_by = id, deleted_at = ?, deleted_by = id, discord_id = NULL
          WHERE id = ? AND suspended_at IS NULL AND suspended_by IS NULL",
    )
    .bind(now)
    .bind(now)
    .bind(user_id)
    .execute(&mut *conn)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("UPDATE user_settings SET is_public = 0 WHERE user_id = ?").bind(user_id).execute(&mut *conn).await?;
    sqlx::query("DELETE FROM user_push_device WHERE user_id = ?").bind(user_id).execute(&mut *conn).await?;
    Ok(true)
}

/// Hides `user_id`'s profile and cover pictures; a failure is logged, the
/// erasure stands.
pub async fn hide_pictures(media: &MediaStore, user_id: &str) {
    for kind in [Picture::Profile, Picture::Cover] {
        if let Err(error) = media.hide(kind, user_id).await {
            tracing::error!(?error, user_id, "hiding an erased account's picture failed");
        }
    }
}
