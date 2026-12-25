//! Office Hours posters (`merge_media_write_payload`, `save_uploaded_image`,
//! `fetch_and_attach_poster`).
//!
//! - An upload is checked from its bytes and saved under a server key
//!   (`media_content/posters/<uuid>.<ext>`) before the write's transaction;
//!   it is kept after the commit or discarded.
//! - Text may only clear the poster (null or blank), name an outside
//!   `http(s)` image for the worker to download, or resend the record's own
//!   poster (its stored value or this server's URL of it). Any other text is
//!   refused with the reason (W4-MED-1, W4-MED-6).
//! - A URL leaves the stored poster as it is until the worker replaces it
//!   (W4-MED-5): Django's edit cleared it meanwhile. The worker is told the
//!   old poster only when it is a key of the poster folder.
//! - The file an edit replaced is deleted after the commit, through the
//!   media guard; a deleted record keeps its file.

use bytes::Bytes;
use platform::celery::Task;
use platform::envelope::{ApiError, ApiResult};
use platform::media::{Key, MediaStore, Purpose, Refused, SaveError, Saved, Stored, Upload, Urls, check};
use serde_json::{Value, json};

/// The worker task that downloads a poster.
pub const TASK: &str = "mu_celery.media_content_tasks.fetch_and_attach_poster";

/// What a body does to the poster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poster {
    /// Not sent, or the stored poster resent: it stays.
    Keep,
    /// Null or blank: cleared.
    Clear,
    /// A new upload, its bytes already checked.
    Upload(Bytes),
    /// An outside image the worker downloads after the commit.
    Fetch(String),
}

/// Django's text for a file that was not stored.
pub fn save_error(e: SaveError) -> ApiError {
    match e {
        SaveError::TooLarge { .. } => ApiError::bad("File size exceeds 5MB limit"),
        SaveError::Empty | SaveError::NotAccepted => ApiError::bad("Invalid or corrupted image file"),
        SaveError::Io(e) => ApiError::internal(e),
    }
}

/// The poster `upload` or the text `raw` asks for, against the record's
/// `current` poster. A value that is not text (true, a list) is left to the
/// field check, which refuses it.
///
/// ```
/// use media_content::poster::{Poster, resolve};
/// use platform::media::MediaStore;
/// use serde_json::json;
/// let m = MediaStore::new("/srv", "https://api.example");
/// let key = "media_content/posters/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.png";
/// let own = format!("https://api.example/muback-media/{key}");
/// assert_eq!(resolve(&m, None, None, Some(key)).unwrap(), Poster::Keep);
/// assert_eq!(resolve(&m, None, Some(&json!(" ")), Some(key)).unwrap(), Poster::Clear);
/// assert_eq!(resolve(&m, None, Some(&json!(own)), Some(key)).unwrap(), Poster::Keep);
/// assert_eq!(resolve(&m, None, Some(&json!(key)), Some(key)).unwrap(), Poster::Keep);
/// assert_eq!(resolve(&m, None, Some(&json!("https://cdn.example/a.png")), None).unwrap(), Poster::Fetch("https://cdn.example/a.png".into()));
/// assert!(resolve(&m, None, Some(&json!(key)), None).is_err(), "another record's key");
/// assert!(resolve(&m, None, Some(&json!("../../etc/passwd")), None).is_err());
/// ```
///
/// # Errors
/// 400 with the reason the upload or the text was refused.
pub fn resolve(
    media: &MediaStore,
    upload: Option<&Upload>,
    raw: Option<&Value>,
    current: Option<&str>,
) -> ApiResult<Poster> {
    if let Some(file) = upload {
        check(Purpose::MediaPoster, &file.bytes).map_err(save_error)?;
        return Ok(Poster::Upload(file.bytes.clone()));
    }
    let text = match raw {
        None | Some(Value::Bool(_) | Value::Array(_) | Value::Object(_)) => return Ok(Poster::Keep),
        Some(Value::Null) => return Ok(Poster::Clear),
        Some(v) => platform::py::to_str(v),
    };
    let text = platform::py::strip(&text);
    if text.is_empty() {
        return Ok(Poster::Clear);
    }
    if current.is_some_and(|c| c == text || media.stored_url(Some(c)).as_deref() == Some(text)) {
        return Ok(Poster::Keep);
    }
    match media.read(Purpose::MediaPoster, text, Urls::Allow) {
        Ok(Stored::Url(url)) => Ok(Poster::Fetch(url)),
        Ok(Stored::Key(_)) => Err(ApiError::bad(Refused::NotAKey.to_string())),
        Err(refused) => Err(ApiError::bad(refused.to_string())),
    }
}

/// Saves an upload; nothing for any other poster.
///
/// # Errors
/// The file could not be written.
pub async fn save(media: &MediaStore, poster: &Poster) -> ApiResult<Option<Saved>> {
    match poster {
        Poster::Upload(bytes) => media.save(Purpose::MediaPoster, bytes).await.map(Some).map_err(save_error),
        _ => Ok(None),
    }
}

/// The value the row stores after the write: the new key, null, or the
/// current value (kept, or kept until the worker replaces it).
pub fn stored(poster: &Poster, saved: Option<&Saved>, current: Option<&str>) -> Option<String> {
    match poster {
        Poster::Upload(_) => saved.map(|s| s.key().as_str().to_owned()),
        Poster::Clear => None,
        Poster::Keep | Poster::Fetch(_) => current.map(str::to_owned),
    }
}

/// The worker call for a URL poster of record `id`; an edit names the old
/// poster when it is a key of the poster folder.
///
/// ```
/// use media_content::poster::{Poster, task};
/// use serde_json::json;
/// let url = Poster::Fetch("https://cdn.example/a.png".into());
/// assert_eq!(task(&url, "r1", None).unwrap().args, json!(["r1", "https://cdn.example/a.png", "posters", "poster_thumbnail"]).as_array().unwrap().clone());
/// let old = "media_content/posters/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.png";
/// assert_eq!(task(&url, "r1", Some(Some(old))).unwrap().args[4], json!(old));
/// assert_eq!(task(&url, "r1", Some(Some("legacy/x.png"))).unwrap().args[4], json!(null));
/// assert!(task(&Poster::Clear, "r1", None).is_none());
/// ```
pub fn task(poster: &Poster, id: &str, edit_of: Option<Option<&str>>) -> Option<Task> {
    let Poster::Fetch(url) = poster else { return None };
    let mut args = vec![json!(id), json!(url), json!("posters"), json!("poster_thumbnail")];
    if let Some(old) = edit_of {
        let key = old.and_then(|o| Key::parse(Purpose::MediaPoster, o)).map(|k| k.as_str().to_owned());
        args.push(json!(key));
    }
    Some(Task::new(TASK, args))
}

/// After a committed edit: deletes the file `old` named when the row now
/// stores something else (only keys of the poster folder are deleted).
pub async fn replaced(media: &MediaStore, old: Option<&str>, new: Option<&str>) {
    if let Err(e) = media.replaced(Purpose::MediaPoster, old, new).await {
        tracing::warn!(error = %e, "media_content: a replaced poster was not deleted");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "media_content/posters/0b7c3f0e-1a2b-4c3d-9e8f-001122334455.png";

    fn media() -> MediaStore {
        MediaStore::new("/srv", "https://api.example")
    }

    #[test]
    fn uploads_are_checked_from_their_bytes() {
        let png = Upload { content_type: "image/png".into(), bytes: Bytes::from_static(b"\x89PNG\r\n\x1a\n0000") };
        assert!(matches!(resolve(&media(), Some(&png), Some(&json!("ignored")), None).unwrap(), Poster::Upload(_)));
        let pdf = Upload { content_type: "image/png".into(), bytes: Bytes::from_static(b"%PDF-1.7") };
        let e = resolve(&media(), Some(&pdf), None, None).unwrap_err();
        assert!(format!("{e:?}").contains("Invalid or corrupted image file"), "{e:?}");
        let empty = Upload { content_type: String::new(), bytes: Bytes::new() };
        assert!(resolve(&media(), Some(&empty), None, None).is_err());
    }

    #[test]
    fn text_is_refused_unless_it_clears_fetches_or_resends() {
        let refused = |raw: Value, current: Option<&str>| {
            format!("{:?}", resolve(&media(), None, Some(&raw), current).unwrap_err())
        };
        assert!(refused(json!("javascript:alert(1)"), None).contains("File key must be an uploaded file."));
        assert!(refused(json!("https://user@cdn.example/a.png"), None).contains("File URL must be a valid"));
        assert!(refused(json!(format!("https://api.example/muback-media/{KEY}")), None).contains("uploaded file"));
        assert!(refused(json!(5), None).contains("uploaded file"));
        assert_eq!(resolve(&media(), None, Some(&json!(null)), Some(KEY)).unwrap(), Poster::Clear);
        assert_eq!(resolve(&media(), None, Some(&json!(true)), Some(KEY)).unwrap(), Poster::Keep);
        assert_eq!(
            resolve(&media(), None, Some(&json!(" legacy/a.png ")), Some("legacy/a.png")).unwrap(),
            Poster::Keep
        );
        let fetched = resolve(&media(), None, Some(&json!("HTTPS://cdn.example/a.png")), Some(KEY)).unwrap();
        assert_eq!(fetched, Poster::Fetch("https://cdn.example/a.png".into()));
    }

    #[test]
    fn the_row_keeps_its_poster_until_an_upload_or_a_clear() {
        assert_eq!(stored(&Poster::Keep, None, Some(KEY)).as_deref(), Some(KEY));
        assert_eq!(stored(&Poster::Fetch("https://x.example/a.png".into()), None, Some(KEY)).as_deref(), Some(KEY));
        assert_eq!(stored(&Poster::Clear, None, Some(KEY)), None);
        assert_eq!(stored(&Poster::Upload(Bytes::new()), None, Some(KEY)), None);
        assert_eq!(task(&Poster::Keep, "r", Some(None)).map(|t| t.name), None);
        assert_eq!(task(&Poster::Fetch("u".into()), "r", Some(None)).unwrap().args[4], json!(null));
    }

    #[tokio::test]
    async fn a_saved_upload_is_a_poster_key_and_a_replaced_one_goes() {
        let root = std::env::temp_dir().join(format!("media-content-poster-{}", uuid::Uuid::new_v4()));
        let m = MediaStore::new(&root, "https://api.example");
        let poster = Poster::Upload(Bytes::from_static(b"\x89PNG\r\n\x1a\n0000"));
        let saved = save(&m, &poster).await.unwrap().unwrap();
        let key = stored(&poster, Some(&saved), None).unwrap();
        assert!(key.starts_with("media_content/posters/") && key.rsplit('.').next() == Some("png"), "{key}");
        let key = saved.keep().as_str().to_owned();
        assert!(root.join(&key).exists());
        assert!(save(&m, &Poster::Clear).await.unwrap().is_none());
        replaced(&m, Some(&key), Some(&key)).await;
        assert!(root.join(&key).exists(), "the same poster stays");
        replaced(&m, Some(&key), None).await;
        assert!(!root.join(&key).exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
