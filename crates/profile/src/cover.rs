//! `cover-pic/`: GET, POST (multipart field `cover`) and DELETE (login).
//!
//! Django trusted the client's content type and saved any bytes as
//! `user/cover/<id>.png`, and replaced the file by deleting it first (a
//! reader could see no cover in between). Here the bytes must be a PNG,
//! JPEG, GIF or WebP image, and the new file is renamed over the old one.

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::media::Picture;
use platform::{ApiError, ApiResult, envelope};
use serde_json::json;

use crate::ProfileState;

/// Largest cover accepted (5 MB, as Django).
pub const MAX_COVER: usize = 5 * 1024 * 1024;
/// Request body limit for the route: room for the 400 answer up to 8 MiB.
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;

/// True when the bytes start like a PNG, JPEG, GIF or WebP image.
///
/// ```
/// assert!(profile::cover::is_image(b"\x89PNG\r\n\x1a\n...."));
/// assert!(profile::cover::is_image(b"RIFF\0\0\0\0WEBPVP8 "));
/// assert!(!profile::cover::is_image(b"<svg xmlns="));
/// ```
pub fn is_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

async fn user_exists(st: &ProfileState, user_id: &str) -> ApiResult<()> {
    let row: Option<(i32,)> =
        sqlx::query_as("SELECT 1 FROM `user` u WHERE u.id = ? AND u.suspended_at IS NULL AND u.suspended_by IS NULL")
            .bind(user_id)
            .fetch_optional(&st.core.pool)
            .await?;
    row.map(|_| ()).ok_or_else(|| ApiError::bad("User not found"))
}

/// `GET cover-pic/`: `{"cover_pic": url | null}`.
pub async fn get_cover(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    user_exists(&st, user.id()).await?;
    let url = st.core.media.url_if_exists(Picture::Cover, user.id()).await;
    Ok(envelope::ok(&json!({"cover_pic": url})))
}

/// `POST cover-pic/`: stores the uploaded cover.
pub async fn upload(
    State(st): State<ProfileState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    user_exists(&st, user.id()).await?;
    let no_file = || ApiError::bad("No cover image provided");
    let mut form = form.map_err(|_| no_file())?;
    let mut cover = None;
    while let Some(field) = form.next_field().await.map_err(|_| no_file())? {
        if field.name() == Some("cover") && field.file_name().is_some() {
            let content_type = field.content_type().unwrap_or("").to_owned();
            let bytes = field.bytes().await.map_err(|_| no_file())?;
            cover = Some((content_type, bytes));
        }
    }
    let (content_type, bytes) = cover.ok_or_else(no_file)?;
    if !content_type.starts_with("image/") || !is_image(&bytes) {
        return Err(ApiError::bad("Expected an image file"));
    }
    if bytes.len() > MAX_COVER {
        return Err(ApiError::bad("Cover image must be under 5 MB"));
    }
    let path = st.core.media.path(Picture::Cover, user.id()).ok_or_else(|| ApiError::bad("User not found"))?;
    let tmp = path.with_extension(format!("png.{}.tmp", uuid::Uuid::new_v4().simple()));
    let write = async {
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        tokio::fs::write(&tmp, &bytes).await?;
        tokio::fs::rename(&tmp, &path).await
    };
    if let Err(e) = write.await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::internal(e));
    }
    Ok(envelope::ok(&json!({"cover_pic": st.core.media.url(Picture::Cover, user.id())})))
}

/// `DELETE cover-pic/`: removes the cover.
pub async fn remove(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    user_exists(&st, user.id()).await?;
    let path = st.core.media.path(Picture::Cover, user.id()).ok_or_else(|| ApiError::bad("No cover image found"))?;
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(envelope::ok_message("Cover image removed successfully")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(ApiError::bad("No cover image found")),
        Err(e) => Err(ApiError::internal(e)),
    }
}
