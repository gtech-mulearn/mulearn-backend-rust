//! The people shown beside comics, contributors and comments, read in one
//! query per page (Django `MinimalUserSerializer`, `CommentUserSerializer`).

use std::collections::HashMap;

use platform::media::{MediaStore, Picture};
use serde::Serialize;
use sqlx::MySqlConnection;

/// `{id, full_name, muid}` (Django `MinimalUserSerializer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Minimal {
    /// The user's id.
    pub id: String,
    /// The user's full name.
    pub full_name: String,
    /// The user's muid.
    pub muid: String,
}

/// `{id, full_name, muid, profile_pic}` (Django `CommentUserSerializer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WithPicture {
    /// The user's id.
    pub id: String,
    /// The user's full name.
    pub full_name: String,
    /// The user's muid.
    pub muid: String,
    /// The profile picture's URL, or `null` without one.
    pub profile_pic: Option<String>,
}

/// The users `ids` (suspended ones too, as Django's related lookups read
/// them), by id. One query; none for no ids.
///
/// # Errors
/// Database errors.
pub async fn minimal(conn: &mut MySqlConnection, ids: &[impl AsRef<str>]) -> sqlx::Result<HashMap<String, Minimal>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<Minimal> =
        platform::sql::fetch_in(&mut *conn, "SELECT id, full_name, muid FROM user WHERE id IN ({ids})", &[], ids)
            .await?;
    Ok(rows.into_iter().map(|u| (u.id.clone(), u)).collect())
}

/// [`minimal`] with each user's profile picture, looked up in one batch
/// (Django stat the disk once per comment and reply).
///
/// # Errors
/// Database errors.
pub async fn with_pictures(
    conn: &mut MySqlConnection,
    media: &MediaStore,
    ids: &[impl AsRef<str>],
) -> sqlx::Result<HashMap<String, WithPicture>> {
    let users = minimal(conn, ids).await?;
    let order: Vec<String> = users.keys().cloned().collect();
    let pictures = media.urls(Picture::Profile, order.clone()).await;
    Ok(order
        .into_iter()
        .zip(pictures)
        .filter_map(|(id, profile_pic)| {
            let u = users.get(&id)?.clone();
            Some((id, WithPicture { id: u.id, full_name: u.full_name, muid: u.muid, profile_pic }))
        })
        .collect())
}
