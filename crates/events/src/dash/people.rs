//! Users as the event serializers show them (`MinimalUserSerializer`:
//! `{id, full_name, muid, profile_pic}`), loaded for many ids at once, and
//! the viewer facts the dashboard reads (wallet karma).

use std::collections::HashMap;

use platform::Core;
use platform::media::Picture;
use platform::sql::fetch_in;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// `MinimalUserSerializer` of every id found, by id.
///
/// # Errors
/// A failed query.
pub async fn minimal(core: &Core, ids: &[&str]) -> sqlx::Result<HashMap<String, Value>> {
    let mut unique: Vec<&str> = ids.to_vec();
    unique.sort_unstable();
    unique.dedup();
    let rows: Vec<(String, String, String)> =
        fetch_in(&core.pool, "SELECT id, full_name, muid FROM `user` WHERE id IN ({ids})", &[], &unique).await?;
    let pictures = core.media.urls(Picture::Profile, rows.iter().map(|r| r.0.clone()).collect()).await;
    Ok(rows
        .into_iter()
        .zip(pictures.into_iter().chain(std::iter::repeat(None)))
        .map(|((id, full_name, muid), pic)| {
            let v = json!({ "id": id, "full_name": full_name, "muid": muid, "profile_pic": pic });
            (id, v)
        })
        .collect())
}

/// One user from [`minimal`]'s map, `null` when missing.
pub fn of<S: std::hash::BuildHasher>(users: &HashMap<String, Value, S>, id: Option<&str>) -> Value {
    id.and_then(|id| users.get(id)).cloned().unwrap_or(Value::Null)
}

/// The user's wallet karma (`Wallet.karma`, 0 without a wallet).
///
/// # Errors
/// A failed query.
pub async fn karma(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<i64> {
    let k: Option<i64> =
        sqlx::query_scalar("SELECT CAST(karma AS SIGNED) FROM wallet WHERE user_id = ? ORDER BY id LIMIT 1")
            .bind(user_id)
            .fetch_optional(conn)
            .await?;
    Ok(k.unwrap_or(0))
}
