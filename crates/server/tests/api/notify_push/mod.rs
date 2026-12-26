//! Push: a learner's devices and settings, and the team's push tools.
//!
//! The push config and the stats are global, so every test holds [`PUSH`]
//! and removes the rows it wrote. Team tests reuse the announcement tests'
//! [`Team`](crate::notify_team::Team) actors (offsets 8 and up), which hold
//! the feed's lock as well; [`PUSH`] is always taken first.

mod admin;
mod campaigns;
mod config_hours;
mod devices;
mod prefs;
mod sending;
mod test_push;

use sqlx::MySqlPool;
use tokio::sync::Mutex;

use crate::common::Fixture;

/// Held by every push test.
pub static PUSH: Mutex<()> = Mutex::const_new(());

/// Active users with no push device (on `user u`).
pub const DEVICELESS: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_push_device d WHERE d.user_id = u.id)";

/// An FCM-shaped token ending in `tag`.
pub fn fcm(tag: &str) -> String {
    format!("fK3x:APA91b{}{tag}", "Ab-_9".repeat(8))
}

/// Deletes every device with a [`fcm`] token, whoever holds it now: a
/// test that stopped half-way must not shift the next run's fixtures.
pub async fn forget_tokens(pool: &MySqlPool) {
    let prefix = fcm("");
    sqlx::query("DELETE FROM user_push_device WHERE LEFT(token, CHAR_LENGTH(?)) = ?")
        .bind(&prefix)
        .bind(&prefix)
        .execute(pool)
        .await
        .unwrap();
}

/// Removes `users`' devices, settings, deliveries and campaigns.
pub async fn forget(pool: &MySqlPool, users: &[&Fixture]) {
    for user in users {
        for sql in [
            "DELETE FROM user_push_device WHERE user_id = ?",
            "DELETE FROM user_push_preference WHERE user_id = ?",
            "DELETE FROM push_delivery_log WHERE user_id = ?",
            "DELETE FROM push_campaign WHERE created_by = ?",
        ] {
            sqlx::query(sql).bind(&user.id).execute(pool).await.unwrap();
        }
    }
}
