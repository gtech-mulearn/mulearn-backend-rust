//! Picture uploads: the file of a multipart field, checked as Django's
//! picture routes check it.

use super::{MAX_PICTURE, is_image, worker_image_type};

/// A file sent in a multipart body.
#[derive(Debug)]
pub struct Upload {
    /// The type the client named (`""` when none).
    pub content_type: String,
    /// The file's bytes.
    pub bytes: bytes::Bytes,
}

/// The file sent in the multipart field `name`, the last one when repeated
/// (DRF `request.FILES.get(name)`): a part with a file name. `None` when
/// the body is not multipart, cannot be read or has no such file.
pub async fn uploaded_file(
    form: Result<axum::extract::Multipart, axum::extract::multipart::MultipartRejection>,
    name: &str,
) -> Option<Upload> {
    let mut form = form.ok()?;
    let mut file = None;
    while let Some(field) = form.next_field().await.ok()? {
        if field.name() == Some(name) && field.file_name().is_some() {
            let content_type = field.content_type().unwrap_or("").to_owned();
            file = Some(Upload { content_type, bytes: field.bytes().await.ok()? });
        }
    }
    file
}

/// Refusals of one picture route, in its Django wording.
#[derive(Debug, Clone, Copy)]
pub struct PictureTexts {
    /// No file in the field.
    pub missing: &'static str,
    /// A file that is not a PNG, JPEG, GIF or WebP image, or whose client
    /// type is not `image/...`.
    pub not_image: &'static str,
    /// A file over [`MAX_PICTURE`].
    pub too_big: &'static str,
}

/// The bytes of an uploaded picture, checked in Django's order: present,
/// an image, then not too big.
///
/// ```
/// use platform::media::{MAX_PICTURE, PictureTexts, Upload, check_picture};
/// let t = PictureTexts { missing: "none", not_image: "bad", too_big: "big" };
/// let up = |ct: &str, b: &[u8]| Some(Upload { content_type: ct.into(), bytes: bytes::Bytes::copy_from_slice(b) });
/// assert!(check_picture(None, &t).is_err());
/// assert!(check_picture(up("text/plain", b"GIF89a.."), &t).is_err());
/// assert!(check_picture(up("image/png", b"<svg"), &t).is_err());
/// let mut big = b"GIF89a".to_vec();
/// big.resize(MAX_PICTURE + 1, 0);
/// assert!(check_picture(up("image/gif", &big), &t).is_err());
/// assert_eq!(&check_picture(up("image/gif", b"GIF89a.."), &t).unwrap()[..], b"GIF89a..");
/// ```
///
/// # Errors
/// 400 with the matching text of `texts`.
pub fn check_picture(upload: Option<Upload>, texts: &PictureTexts) -> Result<bytes::Bytes, crate::ApiError> {
    checked(upload, texts, |b| is_image(b).then_some(())).map(|(bytes, ())| bytes)
}

/// [`check_picture`] for a picture sent on to the media worker: a JPEG,
/// PNG or WebP image (no GIF); the bytes and their type.
///
/// ```
/// use platform::media::{PictureTexts, Upload, check_worker_picture};
/// let t = PictureTexts { missing: "none", not_image: "bad", too_big: "big" };
/// let up = |b: &[u8]| Some(Upload { content_type: "image/png".into(), bytes: bytes::Bytes::copy_from_slice(b) });
/// assert_eq!(check_worker_picture(up(b"\x89PNG\r\n\x1a\n"), &t).unwrap().1, "image/png");
/// assert!(check_worker_picture(up(b"GIF89a.."), &t).is_err());
/// ```
///
/// # Errors
/// 400 with the matching text of `texts`.
pub fn check_worker_picture(
    upload: Option<Upload>,
    texts: &PictureTexts,
) -> Result<(bytes::Bytes, &'static str), crate::ApiError> {
    checked(upload, texts, worker_image_type)
}

/// The checks of both: present, an `image/` type whose bytes `sniff`
/// reads, then not too big.
fn checked<T>(
    upload: Option<Upload>,
    texts: &PictureTexts,
    sniff: impl Fn(&[u8]) -> Option<T>,
) -> Result<(bytes::Bytes, T), crate::ApiError> {
    let Some(Upload { content_type, bytes }) = upload else { return Err(crate::ApiError::bad(texts.missing)) };
    let kind = sniff(&bytes).filter(|_| content_type.starts_with("image/"));
    let Some(kind) = kind else { return Err(crate::ApiError::bad(texts.not_image)) };
    if bytes.len() > MAX_PICTURE {
        return Err(crate::ApiError::bad(texts.too_big));
    }
    Ok((bytes, kind))
}

/// [`check_picture`] over the file in multipart field `name`.
///
/// # Errors
/// As [`check_picture`].
pub async fn picture_upload(
    form: Result<axum::extract::Multipart, axum::extract::multipart::MultipartRejection>,
    name: &str,
    texts: &PictureTexts,
) -> Result<bytes::Bytes, crate::ApiError> {
    check_picture(uploaded_file(form, name).await, texts)
}
