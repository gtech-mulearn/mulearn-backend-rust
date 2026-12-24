//! `POST ig/{ig_id}/impact-projects/{project_id}/image/` (multipart field
//! `image`), for the group's managers: stores
//! `impact_project/image/<id>.png` and answers `{"image": url}`.
//!
//! Django trusted the client's content type and deleted the old file
//! before saving the new one. Here the bytes must be a PNG, JPEG, GIF or
//! WebP image and the new file is renamed over the old one
//! ([`platform::media::MediaStore::replace`], W2-IGA-60). The picture stays
//! a file on this server: Django's media worker takes only group covers and
//! icons, so moving project images to it needs a Django change. A new image
//! moves the group list's version on, as the project writes do (W2-IGA-61).

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::media::{MAX_PICTURE, Picture, Upload, is_image, uploaded_file};
use serde_json::json;

use super::{NO_PROJECT, managed, project_of};
use crate::GroupsState;

/// Request body limit for the route: room for the 400 answer up to 8 MiB.
pub const BODY_LIMIT: usize = 8 * 1024 * 1024;

/// Why an upload is refused, in Django's order and words.
///
/// ```
/// use groups::projects::image::refusal;
/// assert_eq!(refusal("image/svg+xml", b"<svg/>"), Some("Expected an image file"));
/// assert_eq!(refusal("text/plain", b"\x89PNG\r\n\x1a\n"), Some("Expected an image file"));
/// assert_eq!(refusal("image/png", b"\x89PNG\r\n\x1a\n"), None);
/// ```
pub fn refusal(content_type: &str, bytes: &[u8]) -> Option<&'static str> {
    if !content_type.starts_with("image/") || !is_image(bytes) {
        return Some("Expected an image file");
    }
    (bytes.len() > MAX_PICTURE).then_some("Image must be under 5 MB")
}

/// `POST ig/{ig_id}/impact-projects/{project_id}/image/`.
pub async fn upload(
    State(st): State<GroupsState>,
    user: AuthUser,
    Path((ig_id, project_id)): Path<(String, String)>,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    managed(&st, user.id(), &ig_id).await?;
    project_of(&mut *st.core.pool.acquire().await?, &ig_id, &project_id, false).await?;
    let Some(Upload { content_type, bytes }) = uploaded_file(form, "image").await else {
        return Err(ApiError::bad("No image provided"));
    };
    if let Some(text) = refusal(&content_type, &bytes) {
        return Err(ApiError::bad(text));
    }
    match st.core.media.replace(Picture::ImpactProject, &project_id, &bytes).await {
        Ok(()) => {
            st.core.django_cache.bump_ig_list().await;
            Ok(envelope::ok(&json!({ "image": st.core.media.url(Picture::ImpactProject, &project_id) })))
        }
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => Err(ApiError::bad(NO_PROJECT)),
        Err(e) => Err(ApiError::internal(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_images_are_refused_after_the_type() {
        let mut big = b"GIF89a".to_vec();
        big.resize(MAX_PICTURE + 1, 0);
        assert_eq!(refusal("image/gif", &big), Some("Image must be under 5 MB"));
        big.truncate(MAX_PICTURE);
        assert_eq!(refusal("image/gif", &big), None);
        assert_eq!(refusal("text/gif", &big), Some("Expected an image file"));
    }
}
