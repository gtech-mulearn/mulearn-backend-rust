//! `POST chapters/upload-url/` (`ChapterUploadURLAPI`): stores one chapter
//! image or PDF for a comic the caller may edit and answers its key and URL.
//!
//! | Step | Answer |
//! |---|---|
//! | `chapter_id` (a live chapter of a live comic, the `comic_id` sent if any, not archived) or `comic_id` (a live comic) | 404, 400 |
//! | neither sent | 400 [`TARGET_REQUIRED`] (W4-MUC-3) |
//! | an Admin, or the comic's creator or an editor | 403 |
//! | a `file` part | 400 "No file provided." |
//! | its type from the bytes and its size | 400, Django's texts |
//! | room in the caller's quota | 400 [`QUOTA_REACHED`] (W4-MUC-3) |
//!
//! The file is stored under a key tied to the caller ([`Uploads::new_key`]),
//! which the cover, page and register steps accept only from that caller.
//!
//! [`Uploads::new_key`]: crate::files::Uploads::new_key

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::response::Response;
use axum::routing::post;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::form::multipart::read;
use platform::media::{MAX_IMAGE, MAX_PDF, Purpose, SaveError, check};
use platform::py::to_str;
use serde_json::json;
use sqlx::MySqlConnection;

use crate::access::{CHAPTER_ARCHIVED, Comic, Viewer, live_chapter, live_comic};
use crate::chapters::{CHAPTER_NOT_FOUND, COMIC_NOT_FOUND};
use crate::files::QUOTA_REACHED;
use crate::{ComicsState, PREFIX};

/// The largest body the route reads: a PDF and its form fields.
pub const BODY_LIMIT: usize = MAX_PDF + 1024 * 1024;

/// The refusal of an upload that names no chapter or comic (W4-MUC-3).
pub const TARGET_REQUIRED: &str = "chapter_id or comic_id is required.";

/// The refusal of a caller who does not edit the comic.
pub const NOT_ALLOWED: &str = "You do not have permission to upload comic files.";

/// Django's `UploadRejected` text for a file `check` refused.
///
/// ```
/// use platform::media::{MAX_IMAGE, MAX_PDF, SaveError};
/// use comics::uploads::refusal;
/// assert_eq!(refusal(&SaveError::Empty), "The file is empty.");
/// assert_eq!(refusal(&SaveError::TooLarge { max: MAX_PDF }), "File must be under 20 MB.");
/// assert_eq!(refusal(&SaveError::TooLarge { max: MAX_IMAGE }), "Image file must be under 5 MB.");
/// ```
pub fn refusal(e: &SaveError) -> &'static str {
    match e {
        SaveError::Empty => "The file is empty.",
        SaveError::TooLarge { max } if *max == MAX_IMAGE => "Image file must be under 5 MB.",
        SaveError::TooLarge { .. } => "File must be under 20 MB.",
        SaveError::NotAccepted | SaveError::Io(_) => {
            "Unsupported file type. Only images (JPEG, PNG, WebP, GIF) and PDFs are allowed."
        }
    }
}

/// The comic the upload is for, from `chapter_id` or else `comic_id`
/// (Django's `_upload_permission_error` before its role check).
///
/// # Errors
/// 404 for a chapter or comic that is not live; 400 for a chapter of
/// another comic, an archived chapter, or neither id.
pub async fn target(conn: &mut MySqlConnection, body: &Body) -> ApiResult<Comic> {
    let comic_id = body.truthy("comic_id").map(to_str);
    if let Some(chapter_id) = body.truthy("chapter_id").map(to_str) {
        let (chapter, comic) =
            live_chapter(conn, &chapter_id).await?.ok_or_else(|| ApiError::NotFoundText(CHAPTER_NOT_FOUND.into()))?;
        if comic_id.is_some_and(|id| id != chapter.comic_id) {
            return Err(ApiError::bad("The chapter does not belong to that comic."));
        }
        if chapter.is_archived() {
            return Err(ApiError::bad(CHAPTER_ARCHIVED));
        }
        return Ok(comic);
    }
    match comic_id {
        Some(id) => live_comic(conn, &id).await?.ok_or_else(|| ApiError::NotFoundText(COMIC_NOT_FOUND.into())),
        None => Err(ApiError::bad(TARGET_REQUIRED)),
    }
}

/// `POST chapters/upload-url/`: "File uploaded successfully." and
/// `{upload_url, image_key}`.
///
/// # Errors
/// The refusals in the module table.
pub async fn upload(State(st): State<ComicsState>, user: AuthUser, req: Request) -> ApiResult<Response> {
    let (body, file) = read(req, "file").await?;
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let comic = target(&mut conn, &body).await?;
    if !viewer.is_admin() && !viewer.edits(&mut conn, &comic).await? {
        return Err(ApiError::Forbidden(NOT_ALLOWED.into()));
    }
    drop(conn);
    let file = file.ok_or_else(|| ApiError::bad("No file provided."))?;
    let format = check(Purpose::ComicPage, &file.bytes).map_err(|e| ApiError::bad(refusal(&e)))?;
    if !st.uploads.has_room(user.id(), file.bytes.len()).await.map_err(ApiError::internal)? {
        return Err(ApiError::bad(QUOTA_REACHED));
    }
    let key =
        st.uploads.new_key(user.id(), format).ok_or_else(|| ApiError::internal(std::io::Error::other("no key")))?;
    st.uploads.write(&key, &file.bytes).await.map_err(ApiError::internal)?;
    let data = json!({"upload_url": st.uploads.url(&key), "image_key": key.as_str()});
    Ok(envelope::ok_with(&Message::general("File uploaded successfully."), &data))
}

/// This module's routes.
pub(crate) fn routes() -> Router<ComicsState> {
    Router::new()
        .route(&format!("{PREFIX}/chapters/upload-url/"), post(upload).layer(DefaultBodyLimit::max(BODY_LIMIT)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_has_djangos_text() {
        assert!(refusal(&SaveError::NotAccepted).starts_with("Unsupported file type."));
        assert!(refusal(&SaveError::Io(std::io::Error::other("x"))).starts_with("Unsupported"));
        assert_eq!(refusal(&SaveError::TooLarge { max: 1 }), "File must be under 20 MB.");
    }

    #[test]
    fn the_body_limit_takes_a_full_pdf() {
        assert_eq!(BODY_LIMIT - MAX_PDF, 1024 * 1024);
    }
}
