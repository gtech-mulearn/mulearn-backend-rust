//! Account erasure as a soft delete ([ADR 0012](../../../docs/adr/0012-account-deletion-is-soft-delete.md)):
//! the `user` row is never deleted, so no one else's data cascades away and
//! no audit column is rewritten.
//!
//! In the caller's transaction: the account is suspended and marked
//! deleted (both pointing at the account itself, whose foreign keys cascade),
//! its profile turns private, its Discord id is freed, its cover on R2
//! turns private, and its push devices, pending reset links and login OTPs
//! go. After the commit ([`after`]) its
//! tokens are refused, its cached roles go stale, its pending codes go and
//! its pictures are hidden. A purge job anonymises the row after the 30-day
//! grace period.

use chrono::NaiveDateTime;
use email_verification::codes::Codes;
use email_verification::proof;
use platform::Core;
use platform::media::{MediaStore, Picture};
use platform::media_attach::{self, USER_COVER};
use sqlx::MySqlConnection;

/// Erases `user_id` at `now`; whether an active account was there.
///
/// # Errors
/// A failed query.
pub async fn erase(conn: &mut MySqlConnection, user_id: &str, now: NaiveDateTime) -> sqlx::Result<bool> {
    let done = sqlx::query(concat!(
        "UPDATE `user` u SET u.suspended_at = ?, u.suspended_by = u.id, u.deleted_at = ?, u.deleted_by = u.id,
                    u.discord_id = NULL
              WHERE u.id = ? AND ",
        platform::active_user!()
    ))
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
    media_attach::hide_slot(conn, &USER_COVER, user_id, user_id).await?;
    proof::forget_access(conn, user_id).await?;
    Ok(true)
}

/// What follows a committed [`erase`] of `user_id`: this process refuses
/// their tokens at once, Django's and Rust's cached roles go stale, codes
/// still waiting for them go, and their pictures are hidden.
pub async fn after(core: &Core, user_id: &str) {
    core.auth.forget(user_id).await;
    core.permissions.invalidate(user_id).await;
    Codes::new(&core.django_cache, &core.settings.secret_key).revoke(user_id).await;
    hide_pictures(&core.media, user_id).await;
}

/// Hides `user_id`'s profile and cover pictures; a failure is logged, the
/// erasure stands.
async fn hide_pictures(media: &MediaStore, user_id: &str) {
    for kind in [Picture::Profile, Picture::Cover] {
        if let Err(error) = media.hide(kind, user_id).await {
            tracing::error!(?error, user_id, "hiding an erased account's picture failed");
        }
    }
}
