//! Making uploaded images the images of a record (Django
//! `utils/media_service.py`: `parse_media_ids`, `set_attachments`,
//! `clear_target`).
//!
//! A slot is one record's images for one role (`target_type`, `target_id`,
//! `role`). A client sends the media ids it wants in a slot, in display
//! order; ids already there stay, new ones must be the caller's finished
//! uploads for that purpose, and ids no longer listed are detached. An asset
//! that no record uses any more moves to `DELETING`, and the cleanup job
//! removes it. Every write runs in the caller's transaction, after its
//! permission checks, and locks the slot and the assets it reads.
//!
//! The attachment id is the table's own (`AUTO_INCREMENT`): Django's model
//! still declares a uuid there.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDateTime;
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::sql::{Arg, query_as_in, query_in};
use crate::time::now_micros;

/// Who may upload for a purpose (Django `Purpose.can_upload`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadRule {
    /// An interest group's editors; for a new group, whoever may create or
    /// request one (Django `_can_upload_ig_image`).
    IgImage,
    /// The signed-in user, for their own record only.
    Owner,
}

/// What can be uploaded for a slot and what the slot holds (Django
/// `utils/media_purposes.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Purpose {
    /// The purpose an upload was made for.
    pub name: &'static str,
    /// Storage folder; objects are `<folder>/<uuid>.webp`.
    pub folder: &'static str,
    /// `media_attachment.target_type` of the records.
    pub target_type: &'static str,
    /// `media_attachment.role` of the slot.
    pub role: &'static str,
    /// 1 for a single image; more for an ordered list.
    pub max_count: usize,
    /// The largest original file the worker takes.
    pub max_bytes: u64,
    /// The stored image is scaled down to fit this many pixels a side.
    pub max_dimension: u32,
    /// Who may upload.
    pub rule: UploadRule,
}

const MIB: u64 = 1024 * 1024;

/// An interest group's cover.
pub const IG_COVER: Purpose = Purpose {
    name: "ig_cover",
    folder: "interest_group/cover",
    target_type: "interest_group",
    role: "cover",
    max_count: 1,
    max_bytes: 5 * MIB,
    max_dimension: 2000,
    rule: UploadRule::IgImage,
};
/// An interest group's icon.
pub const IG_ICON: Purpose = Purpose {
    name: "ig_icon",
    folder: "interest_group/icon",
    target_type: "interest_group",
    role: "icon",
    max_count: 1,
    max_bytes: 5 * MIB,
    max_dimension: 512,
    rule: UploadRule::IgImage,
};
/// A user's profile cover (ADR 0015).
pub const USER_COVER: Purpose = Purpose {
    name: "user_cover",
    folder: "user/cover",
    target_type: "user",
    role: "cover",
    max_count: 1,
    max_bytes: 5 * MIB,
    max_dimension: 2000,
    rule: UploadRule::Owner,
};

/// Every purpose.
pub static PURPOSES: [Purpose; 3] = [IG_COVER, IG_ICON, USER_COVER];

/// The purpose called `name` (Django `get_purpose`).
///
/// ```
/// use platform::media_attach::{USER_COVER, purpose};
/// assert_eq!(purpose("user_cover"), Some(&USER_COVER));
/// assert_eq!(purpose("User_cover"), None);
/// ```
pub fn purpose(name: &str) -> Option<&'static Purpose> {
    PURPOSES.iter().find(|p| p.name == name)
}

/// Whether `value` is a media id: `med_` and 22 ASCII letters or digits.
///
/// ```
/// use platform::media_attach::is_media_id;
/// assert!(is_media_id("med_lm2WnBuLafi7hcm0OZW6Qt"));
/// assert!(!is_media_id("med_lm2WnBuLafi7hcm0OZW6Q") && !is_media_id("img_lm2WnBuLafi7hcm0OZW6Qt"));
/// assert!(!is_media_id("med_lm2WnBuLafi7hcm0OZW6Q-") && !is_media_id("med_lm2WnBuLafi7hcm0OZW6Qé"));
/// ```
pub fn is_media_id(value: &str) -> bool {
    crate::media_grants::is_id(value, crate::media_grants::MEDIA_ID_PREFIX)
}

/// The media ids a client sent for one slot, checked for shape: a single
/// image slot takes an id, or null or `""` to empty it; a list slot takes a
/// list. An empty list empties the slot.
///
/// ```
/// use platform::media_attach::{IG_COVER, parse_media_ids};
/// use serde_json::json;
/// let id = "med_lm2WnBuLafi7hcm0OZW6Qt";
/// assert_eq!(parse_media_ids(&json!(id), &IG_COVER), Ok(vec![id.to_owned()]));
/// assert_eq!(parse_media_ids(&json!(null), &IG_COVER), Ok(vec![]));
/// assert_eq!(parse_media_ids(&json!(""), &IG_COVER), Ok(vec![]));
/// assert_eq!(parse_media_ids(&json!("x"), &IG_COVER), Err("Invalid media id".to_owned()));
/// ```
pub fn parse_media_ids(value: &Value, purpose: &Purpose) -> Result<Vec<String>, String> {
    let single;
    let items = if purpose.max_count == 1 {
        if value.is_null() || value.as_str() == Some("") {
            return Ok(Vec::new());
        }
        single = [value.clone()];
        &single[..]
    } else {
        value
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| format!("Expected a list of media ids for {}", purpose.name))?
    };
    if items.len() > purpose.max_count {
        return Err(format!("At most {} image(s) allowed for {}", purpose.max_count, purpose.name));
    }
    let ids: Vec<String> = items
        .iter()
        .map(|v| v.as_str().filter(|s| is_media_id(s)).map(str::to_owned))
        .collect::<Option<_>>()
        .ok_or_else(|| "Invalid media id".to_owned())?;
    if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Err("The same image is listed twice".to_owned());
    }
    Ok(ids)
}

/// Why a slot was not changed (Django `MediaError`); the text is shown as is.
#[derive(Debug, thiserror::Error)]
pub enum AttachError {
    /// The client's ids were refused.
    #[error("{0}")]
    Refused(String),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// An asset as the checks read it.
#[derive(sqlx::FromRow)]
struct Asset {
    id: String,
    purpose: String,
    owner_id: Option<String>,
    status: String,
    expires_at: Option<NaiveDateTime>,
}

/// Why a new id may not go into the slot, in Django's order of checks.
fn refusal(asset: Option<&Asset>, purpose: &Purpose, user_id: &str, now: NaiveDateTime) -> Option<&'static str> {
    let Some(asset) = asset.filter(|a| a.purpose == purpose.name) else {
        return Some("Image not found. Please upload it again");
    };
    if asset.owner_id.as_deref() != Some(user_id) {
        return Some("This image was uploaded by another user");
    }
    match asset.status.as_str() {
        "PENDING" => Some("This image has not finished uploading"),
        "ATTACHED" => Some("This image is already used elsewhere. Please upload it again"),
        "READY" if asset.expires_at.is_none_or(|at| at > now) => None,
        _ => Some("This upload has expired. Please upload the image again"),
    }
}

/// Makes `value` (what the client sent) the images of the slot of
/// `purpose` on `target_id`. Changes nothing when it refuses.
pub async fn set(
    conn: &mut MySqlConnection,
    purpose: &Purpose,
    target_id: &str,
    value: &Value,
    user_id: &str,
) -> Result<(), AttachError> {
    let ids = parse_media_ids(value, purpose).map_err(AttachError::Refused)?;
    let now = now_micros();
    let current: Vec<(i64, String, i32)> = sqlx::query_as(
        "SELECT id, media_id, sort_order FROM media_attachment
         WHERE target_type = ? AND target_id = ? AND role = ? FOR UPDATE",
    )
    .bind(purpose.target_type)
    .bind(target_id)
    .bind(purpose.role)
    .fetch_all(&mut *conn)
    .await?;
    let held: HashMap<&str, (i64, i32)> = current.iter().map(|(id, m, o)| (m.as_str(), (*id, *o))).collect();
    let assets = lock_assets(conn, &ids).await?;
    for id in ids.iter().filter(|id| !held.contains_key(id.as_str())) {
        if let Some(why) = refusal(assets.get(id.as_str()), purpose, user_id, now) {
            return Err(AttachError::Refused(why.to_owned()));
        }
    }
    let removed: Vec<(i64, String)> =
        current.iter().filter(|(_, m, _)| !ids.contains(m)).map(|(id, m, _)| (*id, m.clone())).collect();
    detach(conn, &removed, user_id, now).await?;
    for (order, id) in (0_i32..).zip(&ids) {
        if let Some(&(row, was)) = held.get(id.as_str()) {
            if was != order {
                sqlx::query("UPDATE media_attachment SET sort_order = ? WHERE id = ?")
                    .bind(order)
                    .bind(row)
                    .execute(&mut *conn)
                    .await?;
            }
            continue;
        }
        sqlx::query(
            "INSERT INTO media_attachment (media_id, target_type, target_id, role, sort_order, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(purpose.target_type)
        .bind(target_id)
        .bind(purpose.role)
        .bind(order)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "UPDATE media_asset SET status = 'ATTACHED', expires_at = NULL, updated_by = ?, updated_at = ? WHERE id = ?",
        )
        .bind(user_id)
        .bind(now)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Detaches every image of a record (when the record is deleted).
pub async fn clear(conn: &mut MySqlConnection, target_type: &str, target_id: &str, user_id: &str) -> sqlx::Result<()> {
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, media_id FROM media_attachment WHERE target_type = ? AND target_id = ? FOR UPDATE")
            .bind(target_type)
            .bind(target_id)
            .fetch_all(&mut *conn)
            .await?;
    detach(conn, &rows, user_id, now_micros()).await.map(|_| ())
}

/// Detaches the images of one slot of a record; whether it held any.
pub async fn clear_slot(
    conn: &mut MySqlConnection,
    purpose: &Purpose,
    target_id: &str,
    user_id: &str,
) -> sqlx::Result<bool> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, media_id FROM media_attachment WHERE target_type = ? AND target_id = ? AND role = ? FOR UPDATE",
    )
    .bind(purpose.target_type)
    .bind(target_id)
    .bind(purpose.role)
    .fetch_all(&mut *conn)
    .await?;
    detach(conn, &rows, user_id, now_micros()).await
}

/// Turns the images of one slot of a record private, so `resolve/` stops
/// naming them; they stay attached, so support can bring them back
/// (ADR 0012). How many were public.
pub async fn hide_slot(
    conn: &mut MySqlConnection,
    purpose: &Purpose,
    target_id: &str,
    user_id: &str,
) -> sqlx::Result<u64> {
    let done = sqlx::query(
        "UPDATE media_asset a JOIN media_attachment t ON t.media_id = a.id
            SET a.visibility = 'PRIVATE', a.updated_by = ?, a.updated_at = ?
          WHERE t.target_type = ? AND t.target_id = ? AND t.role = ? AND a.visibility = 'PUBLIC'",
    )
    .bind(user_id)
    .bind(now_micros())
    .bind(purpose.target_type)
    .bind(target_id)
    .bind(purpose.role)
    .execute(&mut *conn)
    .await?;
    Ok(done.rows_affected())
}

/// The first image of the slot of `purpose` on each of `target_ids`
/// (target id to media id), in one query.
pub async fn first_images<'c, E>(
    executor: E,
    purpose: &Purpose,
    target_ids: &[String],
) -> sqlx::Result<HashMap<String, String>>
where
    E: sqlx::Executor<'c, Database = sqlx::MySql>,
{
    let sql = "SELECT target_id, media_id FROM media_attachment
               WHERE target_type = ? AND role = ? AND target_id IN ({ids}) ORDER BY sort_order DESC, id DESC";
    let before = [Arg::Str(purpose.target_type.to_owned()), Arg::Str(purpose.role.to_owned())];
    let rows: Vec<(String, String)> = crate::sql::fetch_in(executor, sql, &before, target_ids).await?;
    // Rows come last image first; collecting keeps the last row per target.
    Ok(rows.into_iter().collect())
}

/// Removes the attachment rows `rows` (id, media id) and releases the
/// assets nothing uses any more; whether there were any.
async fn detach(
    conn: &mut MySqlConnection,
    rows: &[(i64, String)],
    user_id: &str,
    now: NaiveDateTime,
) -> sqlx::Result<bool> {
    if rows.is_empty() {
        return Ok(false);
    }
    let ids: Vec<String> = rows.iter().map(|(id, _)| id.to_string()).collect();
    query_in("DELETE FROM media_attachment WHERE id IN ({ids})", &[], &ids).execute(&mut *conn).await?;
    release_unused(conn, rows.iter().map(|(_, m)| m.as_str()).collect(), user_id, now).await?;
    Ok(true)
}

/// The assets of `ids`, locked, by id.
async fn lock_assets(conn: &mut MySqlConnection, ids: &[String]) -> sqlx::Result<HashMap<String, Asset>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = "SELECT id, purpose, owner_id, CAST(status AS CHAR) AS status, expires_at FROM media_asset
               WHERE id IN ({ids}) FOR UPDATE";
    let found: Vec<Asset> = query_as_in(sql, &[], ids).fetch_all(&mut *conn).await?;
    Ok(found.into_iter().map(|a| (a.id.clone(), a)).collect())
}

/// Moves the assets that no attachment uses any more to `DELETING`.
async fn release_unused(
    conn: &mut MySqlConnection,
    media_ids: HashSet<&str>,
    user_id: &str,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let ids: Vec<&str> = media_ids.into_iter().collect();
    let sql = "UPDATE media_asset a SET a.status = 'DELETING', a.updated_by = ?, a.updated_at = ?
               WHERE a.id IN ({ids}) AND a.status <> 'DELETING'
                 AND NOT EXISTS (SELECT 1 FROM media_attachment t WHERE t.media_id = a.id)";
    query_in(sql, &[Arg::Str(user_id.to_owned()), Arg::Time(now)], &ids).execute(conn).await.map(|_| ())
}

#[cfg(test)]
#[path = "media_attach_tests.rs"]
mod tests;
