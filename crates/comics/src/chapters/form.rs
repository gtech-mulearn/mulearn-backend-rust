//! The body of a chapter create or edit (Django `ChapterWriteSerializer`):
//! `comic`, `title`, `description`, `chapter_number`, `cover_image_key`.
//!
//! - Strict: any other key is "Unknown field." and nothing else is checked.
//! - Field errors are gathered in field order and sent as the general
//!   message (`general_message=serializer.errors`).
//! - A cover must be a file the caller uploaded (W4-MUC-3); a cover equal to
//!   the stored one (or its URL) is kept as it is.

use platform::envelope::ApiError;
use platform::form::{Body, CharSpec, Errors, REQUIRED, pk_text};
use platform::media::MediaStore;
use serde_json::Value;

use super::number::{self, Number};
use crate::files::Uploads;

/// The keys the serializer knows.
pub const FIELDS: [&str; 5] = ["comic", "title", "description", "chapter_number", "cover_image_key"];

/// A title: the model's 150 characters, no blank.
const TITLE: CharSpec = CharSpec::text(150);

/// A description: a `TextField` allowing null and blank.
const DESCRIPTION: CharSpec = CharSpec { max_length: None, ..CharSpec::optional(0) };

/// A cover reference: 255 characters, null and blank allowed.
const COVER: CharSpec = CharSpec::optional(255);

/// The fields a body set; `None` for a field it did not send.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Fields {
    /// The comic key sent (checked by the caller).
    pub comic: Option<String>,
    /// The trimmed title.
    pub title: Option<String>,
    /// The description; `Some(None)` is null.
    pub description: Option<Option<String>>,
    /// The number.
    pub chapter_number: Option<Number>,
    /// The cover to store; `Some(None)` is null.
    pub cover_image_key: Option<Option<String>>,
}

/// What a sent cover means, before the ownership check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cover {
    /// Not sent.
    Unsent,
    /// Null or blank: stored as sent.
    Plain(Option<String>),
    /// A reference to check.
    Reference(String),
}

/// `body`'s unknown keys, as the strict serializer refuses them.
///
/// # Errors
/// "Unknown field." for each, in the general message.
pub fn known_only(body: &Body) -> Result<(), ApiError> {
    if let Some(e) = body.shape_errors() {
        return Err(e.into_general_error());
    }
    body.unknown_fields(&FIELDS).map_or(Ok(()), |e| Err(e.into_general_error()))
}

/// The cover `body` sends.
///
/// ```
/// use comics::chapters::form::{Cover, cover};
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(json!({ "cover_image_key": v }).as_object().unwrap().clone());
/// assert_eq!(cover(&body(json!(null))), Ok(Cover::Plain(None)));
/// assert_eq!(cover(&body(json!("  "))), Ok(Cover::Plain(Some(String::new()))));
/// assert_eq!(cover(&body(json!(" k "))), Ok(Cover::Reference("k".into())));
/// assert_eq!(cover(&Body::default()), Ok(Cover::Unsent));
/// ```
///
/// # Errors
/// The field's message.
pub fn cover(body: &Body) -> Result<Cover, String> {
    if body.get("cover_image_key").is_none() {
        return Ok(Cover::Unsent);
    }
    Ok(match body.char("cover_image_key", &COVER, false)? {
        Some(text) if !text.is_empty() => Cover::Reference(text),
        other => Cover::Plain(other),
    })
}

/// Whose uploads a write may name, and how stored references read.
#[derive(Debug, Clone, Copy)]
pub struct Owner<'a> {
    /// The comic files.
    pub uploads: &'a Uploads,
    /// This server's media URLs.
    pub media: &'a MediaStore,
    /// The caller.
    pub user_id: &'a str,
}

impl Owner<'_> {
    /// `text` as a reference to store: the stored one again (as sent or as
    /// its URL), or a file the caller uploaded (W4-MUC-3).
    ///
    /// # Errors
    /// The refusal's text.
    pub async fn reference(&self, text: &str, current: Option<&str>) -> Result<String, String> {
        if let Some(stored) = current.filter(|c| !c.is_empty())
            && (stored == text || self.media.stored_url(Some(stored)).as_deref() == Some(text))
        {
            return Ok(stored.to_owned());
        }
        self.uploads.own_key(self.user_id, text).await.map(|k| k.as_str().to_owned()).map_err(|r| r.to_string())
    }
}

/// Reads every field but the comic's existence, which the caller checks.
/// `create` makes `title` and `chapter_number` required. `current_cover`
/// is the stored cover, kept when sent again.
///
/// # Errors
/// The field errors, in field order.
pub async fn read(body: &Body, create: bool, owner: Owner<'_>, current_cover: Option<&str>) -> Result<Fields, Errors> {
    let mut e = Errors::default();
    let mut f = Fields::default();
    if let Some(v) = body.get("comic") {
        match pk_text(v, false) {
            Ok(pk) => f.comic = pk,
            Err(m) => e.add("comic", m),
        }
    }
    match body.char("title", &TITLE, create) {
        Ok(t) => f.title = t,
        Err(m) => e.add("title", m),
    }
    if body.get("description").is_some() {
        match body.char("description", &DESCRIPTION, false) {
            Ok(d) => f.description = Some(d),
            Err(m) => e.add("description", m),
        }
    }
    match body.get("chapter_number") {
        Some(v) => match number::read(v) {
            Ok(n) => f.chapter_number = Some(n),
            Err(m) => e.add("chapter_number", m),
        },
        None if create => e.add("chapter_number", REQUIRED),
        None => {}
    }
    match cover(body) {
        Ok(Cover::Unsent) => {}
        Ok(Cover::Plain(v)) => f.cover_image_key = Some(v),
        Ok(Cover::Reference(text)) => match owner.reference(&text, current_cover).await {
            Ok(key) => f.cover_image_key = Some(Some(key)),
            Err(m) => e.add("cover_image_key", m),
        },
        Err(m) => e.add("cover_image_key", m),
    }
    if e.is_empty() { Ok(f) } else { Err(e) }
}

/// The `comic` a body sends as a plain value (for the view's own check).
pub fn comic_value(body: &Body) -> Option<&Value> {
    body.truthy("comic")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn body(v: Value) -> Body {
        let Value::Object(map) = v else { panic!("an object") };
        Body::from_json(map)
    }

    fn media() -> MediaStore {
        MediaStore::new("/nonexistent", "http://media.test")
    }

    fn uploads() -> Uploads {
        Uploads::new("/nonexistent", media(), b"k")
    }

    async fn read_as(b: &Body, create: bool, current: Option<&str>) -> Result<Fields, Errors> {
        let (u, m) = (uploads(), media());
        read(b, create, Owner { uploads: &u, media: &m, user_id: "u" }, current).await
    }

    #[tokio::test]
    async fn create_needs_title_and_number() {
        let e = read_as(&body(json!({})), true, None).await.unwrap_err();
        assert_eq!(serde_json::Value::Object(e.0), json!({"title": [REQUIRED], "chapter_number": [REQUIRED]}));
        let f = read_as(&body(json!({})), false, None).await.unwrap();
        assert_eq!(f, Fields::default());
    }

    #[tokio::test]
    async fn fields_are_cleaned() {
        let b = body(json!({"comic": "c1", "title": "  Hi ", "description": null, "chapter_number": "2",
                            "cover_image_key": ""}));
        let f = read_as(&b, true, None).await.unwrap();
        assert_eq!(f.comic.as_deref(), Some("c1"));
        assert_eq!(f.title.as_deref(), Some("Hi"));
        assert_eq!(f.description, Some(None));
        assert_eq!(f.chapter_number, Some(Number(200)));
        assert_eq!(f.cover_image_key, Some(Some(String::new())));
    }

    #[tokio::test]
    async fn a_foreign_cover_is_refused_and_the_stored_one_kept() {
        let b = body(json!({"cover_image_key": "https://cdn.example/a.png"}));
        let e = read_as(&b, false, None).await.unwrap_err();
        assert_eq!(e.0["cover_image_key"], json!(["File must be an uploaded file, not a URL."]));
        let f = read_as(&b, false, Some("https://cdn.example/a.png")).await.unwrap();
        assert_eq!(f.cover_image_key, Some(Some("https://cdn.example/a.png".into())));
        let as_url = body(json!({"cover_image_key": "http://media.test/muback-media/old/a.png"}));
        let f = read_as(&as_url, false, Some("old/a.png")).await.unwrap();
        assert_eq!(f.cover_image_key, Some(Some("old/a.png".into())));
    }

    #[test]
    fn unknown_keys_are_refused_alone() {
        let err = known_only(&body(json!({"title": "x", "status": "published"}))).unwrap_err();
        let text = format!("{err:?}");
        assert!(text.contains("status") && text.contains("Unknown field."), "{text}");
        assert!(known_only(&body(json!({"title": "x"}))).is_ok());
    }

    #[test]
    fn bad_values_name_their_field() {
        let b = body(json!({"comic": true}));
        assert_eq!(comic_value(&b), Some(&json!(true)));
        assert_eq!(comic_value(&body(json!({"comic": ""}))), None);
    }
}
