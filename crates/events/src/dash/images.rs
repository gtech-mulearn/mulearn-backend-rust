//! The cover and banner of a create or edit body
//! (`merge_event_write_payload`, `event_image_utils.py`), and `tags` sent
//! as JSON text.
//!
//! Each image is an uploaded file, a stored key of its folder, this
//! server's URL of one, or an outside `http(s)` URL, which is downloaded
//! and stored. Anything else is refused, and the download connects only
//! to the address it checked. An edit may resend
//! the value already stored. The type of an upload is read from its bytes.
//!
//! Files written here are not yet named by a committed row: the caller
//! keeps them after its commit, or discards them.

use platform::Core;
use platform::envelope::ApiError;
use platform::form::multipart::Files;
use platform::media::{Fetch, Purpose, SaveError, Saved, Stored, Urls};
use serde_json::{Map, Value};

use crate::rows::EventRow;

/// The image fields and their purposes.
const IMAGES: [(&str, Purpose); 2] = [("cover_image", Purpose::EventCover), ("banner_image", Purpose::EventBanner)];

/// Files written for one request.
#[derive(Debug, Default)]
#[must_use = "keep the files after the commit, or discard them"]
pub struct NewFiles(Vec<Saved>);

impl NewFiles {
    /// The row naming them was committed.
    pub fn keep(self) {
        for saved in self.0 {
            saved.keep();
        }
    }

    /// Nothing names them: delete them.
    pub async fn discard(self) {
        for saved in self.0 {
            saved.discard().await;
        }
    }
}

/// Django's text for a file that was not stored.
fn save_error(e: SaveError) -> ApiError {
    match e {
        SaveError::TooLarge { .. } => ApiError::bad("File size exceeds 5MB limit"),
        SaveError::Empty | SaveError::NotAccepted => ApiError::bad("Invalid or corrupted image file"),
        SaveError::Io(e) => ApiError::internal(e),
    }
}

/// `tags` sent as text: blank is null, otherwise it must be JSON.
///
/// ```
/// use serde_json::{Map, json};
/// let mut p: Map<_, _> = json!({"tags": " [\"a\"] "}).as_object().unwrap().clone();
/// events::dash::images::parse_tags(&mut p).unwrap();
/// assert_eq!(p["tags"], json!(["a"]));
/// let mut p: Map<_, _> = json!({"tags": "["}).as_object().unwrap().clone();
/// assert!(events::dash::images::parse_tags(&mut p).is_err());
/// ```
///
/// # Errors
/// 400 "Invalid JSON for tags".
pub fn parse_tags(payload: &mut Map<String, Value>) -> Result<(), ApiError> {
    if let Some(Value::String(text)) = payload.get("tags") {
        let text = platform::py::strip(text);
        let parsed = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(text).map_err(|_| ApiError::bad("Invalid JSON for tags"))?
        };
        payload.insert("tags".into(), parsed);
    }
    Ok(())
}

/// The value one image field stores, writing a file when needed.
async fn resolve(
    core: &Core,
    purpose: Purpose,
    raw: &Value,
    stored: Option<&str>,
    files: &mut NewFiles,
) -> Result<Value, ApiError> {
    let text = match raw {
        Value::Null => return Ok(Value::Null),
        Value::String(s) => platform::py::strip(s).to_owned(),
        other => platform::py::to_str(other),
    };
    if text.is_empty() {
        return Ok(Value::Null);
    }
    if stored.is_some_and(|s| s == text || core.media.stored_url(Some(s)).as_deref() == Some(text.as_str())) {
        return Ok(Value::String(stored.unwrap_or_default().to_owned()));
    }
    match core.media.read(purpose, &text, Urls::Allow).map_err(|e| ApiError::bad(e.to_string()))? {
        Stored::Key(key) => Ok(Value::String(key.as_str().to_owned())),
        Stored::Url(url) => {
            let fetched = Fetch::public().image(&url, purpose).await.map_err(|e| ApiError::bad(e.to_string()))?;
            let saved = core.media.save(purpose, &fetched.bytes).await.map_err(save_error)?;
            let key = saved.key().as_str().to_owned();
            files.0.push(saved);
            Ok(Value::String(key))
        }
    }
}

/// Resolves the images of `payload` in place: an upload wins (the last
/// file of its part), a field not sent stays unsent, null or blank clears
/// it.
///
/// # Errors
/// The first refusal, in Django's words; the files written so far are
/// deleted.
pub async fn merge(
    core: &Core,
    payload: &mut Map<String, Value>,
    uploads: &Files,
    instance: Option<&EventRow>,
) -> Result<NewFiles, ApiError> {
    let mut files = NewFiles::default();
    for (field, purpose) in IMAGES {
        let stored = instance
            .and_then(|e| if field == "cover_image" { e.cover_image.as_deref() } else { e.banner_image.as_deref() });
        let value = if let Some(upload) = uploads.get(field).and_then(|parts| parts.last()) {
            match core.media.save(purpose, &upload.bytes).await {
                Ok(saved) => {
                    let key = saved.key().as_str().to_owned();
                    files.0.push(saved);
                    Ok(Value::String(key))
                }
                Err(e) => Err(save_error(e)),
            }
        } else if let Some(raw) = payload.get(field) {
            resolve(core, purpose, raw, stored, &mut files).await
        } else {
            continue;
        };
        match value {
            Ok(v) => {
                payload.insert(field.to_owned(), v);
            }
            Err(e) => {
                files.discard().await;
                return Err(e);
            }
        }
    }
    Ok(files)
}

/// Deletes the files an edit replaced (`delete_stale_event_media`): only
/// keys of the image's own folder are ever deleted.
pub async fn replaced(core: &Core, before: &EventRow, after: &EventRow) {
    let pairs = [
        (Purpose::EventCover, &before.cover_image, &after.cover_image),
        (Purpose::EventBanner, &before.banner_image, &after.banner_image),
    ];
    for (purpose, old, new) in pairs {
        if let Err(e) = core.media.replaced(purpose, old.as_deref(), new.as_deref()).await {
            tracing::warn!(error = %e, "events: a replaced image was not deleted");
        }
    }
}
