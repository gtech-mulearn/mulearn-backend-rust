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
use platform::media::{MAX_PICTURE, Picture, Upload, is_image, uploaded_file};
use platform::{ApiError, ApiResult, envelope};
use serde_json::json;

use crate::ProfileState;

/// Largest cover accepted (5 MB, as Django).
pub const MAX_COVER: usize = MAX_PICTURE;
/// Request body limit for the route: room for the 400 answer up to 8 MiB.
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;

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
    let Some(Upload { content_type, bytes }) = uploaded_file(form, "cover").await else {
        return Err(ApiError::bad("No cover image provided"));
    };
    if !content_type.starts_with("image/") || !is_image(&bytes) {
        return Err(ApiError::bad("Expected an image file"));
    }
    if bytes.len() > MAX_COVER {
        return Err(ApiError::bad("Cover image must be under 5 MB"));
    }
    match st.core.media.replace(Picture::Cover, user.id(), &bytes).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => return Err(ApiError::bad("User not found")),
        Err(e) => return Err(ApiError::internal(e)),
    }
    Ok(envelope::ok(&json!({"cover_pic": st.core.media.url(Picture::Cover, user.id())})))
}

/// `DELETE cover-pic/`: removes the cover.
pub async fn remove(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    user_exists(&st, user.id()).await?;
    match st.core.media.remove(Picture::Cover, user.id()).await {
        Ok(true) => Ok(envelope::ok_message("Cover image removed successfully")),
        Ok(false) => Err(ApiError::bad("No cover image found")),
        Err(e) => Err(ApiError::internal(e)),
    }
}
