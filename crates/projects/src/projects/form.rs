//! `ProjectUpdateSerializer` (projects_serializer.py:145-204) and the
//! image checks of `ImageUploadUtils.validate`, as the create and edit
//! read them.
//!
//! - Field errors go in `message.general` as one object, in field order;
//!   keys the serializer does not know are refused first, as the project's
//!   strict serializers refuse them (`mulearnbackend/__init__.py`).
//! - `title` and `description` are required on create (W4-PRJ-7).
//! - Link items are type-checked, their URLs must be safe https links
//!   ([`crate::safe_url`], W4-PRJ-13) and skill ids are de-duplicated
//!   (W4-PRJ-2).
//! - A logo is at most 5 MB, at most [`MAX_IMAGES`] images are taken, and
//!   both are checked from their bytes (W4-PRJ-12).

use std::collections::BTreeSet;

use platform::envelope::ApiError;
use platform::form::{Body, CharSpec, Errors, NULL, REQUIRED, char_field};
use platform::media::{MAX_IMAGE, Purpose, SaveError, Upload, check};
use platform::py;
use platform::sql::{IDS, fetch_in};
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::safe_url::{MAX_LEN, validate_safe_url};

/// Most images one project holds.
pub const MAX_IMAGES: usize = 10;

/// Longest link label (`project_links.label`).
pub const MAX_LINK_LABEL: usize = 50;

/// `ImageUploadUtils.MIN_SIZE_BYTES`.
const MIN_IMAGE: usize = 1024;

/// The example link the link messages show.
const LINK_EXAMPLE: &str = "https://github.com/you/project";

/// The keys the serializer knows; `images` is the file list the view reads.
const KEYS: [&str; 7] = ["title", "description", "status", "logo", "links_json", "skill_ids_json", "images"];

/// `Project.STATUS_CHOICES`.
pub const STATUSES: [&str; 3] = ["draft", "published", "archived"];

const TITLE: CharSpec = CharSpec::text(50);
const DESCRIPTION: CharSpec = CharSpec { max_length: None, ..CharSpec::text(0) };
const JSON_TEXT: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: true, trim: true };

/// What a write does to the logo.
#[derive(Debug)]
pub enum Logo {
    /// Not sent.
    Keep,
    /// Sent as null or an empty form value.
    Clear,
    /// A checked new file.
    New(bytes::Bytes),
}

/// One link item of `links_json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Trimmed label.
    pub label: String,
    /// Trimmed, checked URL.
    pub url: String,
    /// `position`, the item's index when absent.
    pub position: i32,
}

/// The validated fields; `None` where the body left a field out.
#[derive(Debug)]
pub struct Fields {
    /// `title`.
    pub title: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// `status`.
    pub status: Option<String>,
    /// The logo change.
    pub logo: Logo,
    /// The new link list.
    pub links: Option<Vec<Link>>,
    /// The new skill ids, de-duplicated, in order.
    pub skills: Option<Vec<String>>,
}

/// The view's image checks, before the serializer: a general message.
///
/// ```
/// use platform::media::Upload;
/// use projects::projects::check_images;
/// let png = |n: usize| { let mut b = b"\x89PNG\r\n\x1a\n".to_vec(); b.resize(n, 0); Upload { content_type: String::new(), bytes: b.into() } };
/// assert_eq!(check_images(&[png(2048)]), Ok(()));
/// assert_eq!(check_images(&[png(100)]).unwrap_err(), "Image must be at least 1 KB");
/// let text = Upload { content_type: String::new(), bytes: vec![b'x'; 2048].into() };
/// assert_eq!(check_images(&[text]).unwrap_err(), "Unsupported image format. Allowed: gif, jpg, png, webp");
/// assert_eq!(check_images(&(0..11).map(|_| png(2048)).collect::<Vec<_>>()).unwrap_err(), "At most 10 images are allowed.");
/// ```
///
/// # Errors
/// The first refusal.
pub fn check_images(images: &[Upload]) -> Result<(), String> {
    if images.len() > MAX_IMAGES {
        return Err(format!("At most {MAX_IMAGES} images are allowed."));
    }
    for image in images {
        let size = image.bytes.len();
        if size < MIN_IMAGE {
            return Err(format!("Image must be at least {} KB", MIN_IMAGE / 1024));
        }
        if size > MAX_IMAGE {
            return Err(format!("Image must be under {} MB", MAX_IMAGE / (1024 * 1024)));
        }
        if check(Purpose::ProjectImage, &image.bytes).is_err() {
            return Err("Unsupported image format. Allowed: gif, jpg, png, webp".into());
        }
    }
    Ok(())
}

/// One `CharField` as DRF reads it from this view's bodies: in a form, an
/// empty value of a field that is not required is left out (or is `""`
/// when blank is allowed).
pub(crate) fn text(body: &Body, key: &str, spec: &CharSpec, required: bool) -> Result<Option<String>, String> {
    let Some(v) = body.get(key) else { return if required { Err(REQUIRED.into()) } else { Ok(None) } };
    if body.is_form() && !required && v.as_str() == Some("") {
        return Ok(spec.allow_blank.then(String::new));
    }
    char_field(v, spec)
}

/// `status = ChoiceField(choices=STATUS_CHOICES, required=False)`.
fn status(body: &Body) -> Result<Option<String>, String> {
    let Some(v) = body.get("status") else { return Ok(None) };
    if body.is_form() && v.as_str() == Some("") {
        return Ok(None);
    }
    if v.is_null() {
        return Err(NULL.into());
    }
    let text = py::to_str(v);
    if STATUSES.contains(&text.as_str()) { Ok(Some(text)) } else { Err(format!("\"{text}\" is not a valid choice.")) }
}

/// `logo = ImageField(required=False, allow_null=True)`, with the 5 MB cap.
fn logo(body: &Body, file: Option<&Upload>) -> Result<Logo, String> {
    if let Some(file) = file {
        return match check(Purpose::ProjectLogo, &file.bytes) {
            Ok(_) => Ok(Logo::New(file.bytes.clone())),
            Err(SaveError::Empty) => Err("The submitted file is empty.".into()),
            Err(SaveError::TooLarge { max }) => Err(format!("Image must be under {} MB", max / (1024 * 1024))),
            Err(_) => {
                Err("Upload a valid image. The file you uploaded was either not an image or a corrupted image.".into())
            }
        };
    }
    match body.get("logo") {
        None => Ok(Logo::Keep),
        Some(Value::Null) => Ok(Logo::Clear),
        Some(Value::String(s)) if s.is_empty() && body.is_form() => Ok(Logo::Clear),
        Some(_) => Err("The submitted data was not a file. Check the encoding type on the form.".into()),
    }
}

/// What a `*_json` field holds.
enum JsonText {
    /// Left out: keep what is stored.
    Left,
    /// Blank: an empty list.
    Blank,
    /// Text to parse.
    Text(String),
}

/// The JSON text of a `*_json` field.
fn json_text(body: &Body, key: &str) -> Result<JsonText, String> {
    Ok(match text(body, key, &JSON_TEXT, false)? {
        None => JsonText::Left,
        Some(t) if t.is_empty() => JsonText::Blank,
        Some(t) => JsonText::Text(t),
    })
}

/// One `links_json` item, `index` its place in the list.
fn link(index: usize, item: &Value) -> Result<Link, String> {
    let (Some(label), Some(url)) = (item.get("label"), item.get("url")) else {
        return Err("each link must have label and url".into());
    };
    let (Some(label), Some(url)) = (label.as_str(), url.as_str()) else {
        return Err("each link must have label and url".into());
    };
    let (label, url) = (py::strip(label), py::strip(url));
    if label.is_empty() {
        return Err("link.label cannot be empty".into());
    }
    if url.is_empty() {
        return Err("link.url cannot be empty".into());
    }
    if label.chars().count() > MAX_LINK_LABEL {
        return Err(format!("link.label cannot be longer than {MAX_LINK_LABEL} characters"));
    }
    let url = validate_safe_url(url, MAX_LEN, LINK_EXAMPLE)?;
    let position = match item.get("position") {
        None => i32::try_from(index).unwrap_or(i32::MAX),
        Some(v) => v.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or("link.position must be a whole number")?,
    };
    Ok(Link { label: label.to_owned(), url, position })
}

/// `validate_links_json`.
///
/// ```
/// use projects::projects::read_links;
/// let one = r#"[{"label": " Code ", "url": "https://github.com/a/b"}]"#;
/// assert_eq!(read_links(one).unwrap()[0].label, "Code");
/// assert_eq!(read_links("{}").unwrap_err(), "links_json must be a JSON array");
/// assert_eq!(read_links(r#"[{"label": "x"}]"#).unwrap_err(), "each link must have label and url");
/// assert_eq!(read_links(r#"[{"label": 5, "url": "https://a.com"}]"#).unwrap_err(), "each link must have label and url");
/// assert_eq!(read_links("[").unwrap_err(), "links_json must be valid JSON");
/// ```
///
/// # Errors
/// The first refusal, in Django's words where Django had one.
pub fn read_links(text: &str) -> Result<Vec<Link>, String> {
    let data: Value = serde_json::from_str(text).map_err(|_| "links_json must be valid JSON".to_owned())?;
    let Value::Array(items) = data else { return Err("links_json must be a JSON array".into()) };
    items.iter().enumerate().map(|(i, item)| link(i, item)).collect()
}

/// `skill_ids_json` before the lookup: the ids, de-duplicated in order.
///
/// ```
/// use projects::projects::read_skill_ids;
/// assert_eq!(read_skill_ids(r#"["a", "b", "a"]"#).unwrap(), ["a", "b"]);
/// assert_eq!(read_skill_ids("[1]").unwrap_err(), "skill_ids_json must be a JSON array of skill id strings");
/// assert_eq!(read_skill_ids("x").unwrap_err(), "skill_ids_json must be valid JSON");
/// ```
///
/// # Errors
/// Django's messages for text that is not JSON or not a list of strings.
pub fn read_skill_ids(text: &str) -> Result<Vec<String>, String> {
    let data: Value = serde_json::from_str(text).map_err(|_| "skill_ids_json must be valid JSON".to_owned())?;
    let wrong = || "skill_ids_json must be a JSON array of skill id strings".to_owned();
    let Value::Array(items) = data else { return Err(wrong()) };
    let mut seen = BTreeSet::new();
    let mut ids = Vec::with_capacity(items.len());
    for item in items {
        let Value::String(id) = item else { return Err(wrong()) };
        if seen.insert(id.clone()) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// The ids no skill row has, compared exactly as Python's set difference
/// compares them, in Django's message.
fn unknown_skills(ids: &[String], existing: &[String]) -> Option<String> {
    let missing: BTreeSet<&str> =
        ids.iter().map(String::as_str).filter(|id| !existing.iter().any(|e| e == id)).collect();
    let listed: Vec<Value> = missing.into_iter().map(|id| Value::String(id.to_owned())).collect();
    (!listed.is_empty()).then(|| format!("unknown skill ids: {}", py::repr(&Value::Array(listed))))
}

/// `skill_ids_json`, with the one lookup of the ids it names.
async fn skills(conn: &mut MySqlConnection, body: &Body) -> sqlx::Result<Result<Option<Vec<String>>, String>> {
    let text = match json_text(body, "skill_ids_json") {
        Ok(JsonText::Left) => return Ok(Ok(None)),
        Ok(JsonText::Blank) => return Ok(Ok(Some(Vec::new()))),
        Ok(JsonText::Text(text)) => text,
        Err(e) => return Ok(Err(e)),
    };
    let ids = match read_skill_ids(&text) {
        Ok(ids) if ids.is_empty() => return Ok(Ok(Some(ids))),
        Ok(ids) => ids,
        Err(e) => return Ok(Err(e)),
    };
    let found: Vec<(String,)> = fetch_in(conn, &format!("SELECT id FROM skill WHERE id IN ({IDS})"), &[], &ids).await?;
    let existing: Vec<String> = found.into_iter().map(|(id,)| id).collect();
    Ok(unknown_skills(&ids, &existing).map_or(Ok(Some(ids)), Err))
}

/// `r`'s value, or its message added under `key`.
fn field<T>(errors: &mut Errors, key: &str, r: Result<T, String>) -> Option<T> {
    r.map_err(|m| errors.add(key, m)).ok()
}

/// The create (`create`) or partial edit body, with the `logo` file sent.
///
/// # Errors
/// The serializer's errors as the general message, or a database error.
pub async fn read(
    conn: &mut MySqlConnection,
    body: &Body,
    file: Option<&Upload>,
    create: bool,
) -> Result<Fields, ApiError> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&KEYS)) {
        return Err(e.into_general_error());
    }
    let mut errors = Errors::default();
    let e = &mut errors;
    let title = field(e, "title", text(body, "title", &TITLE, create)).flatten();
    let description = field(e, "description", text(body, "description", &DESCRIPTION, create)).flatten();
    let status = field(e, "status", status(body)).flatten();
    let logo = field(e, "logo", logo(body, file)).unwrap_or(Logo::Keep);
    let links = match field(e, "links_json", json_text(body, "links_json")) {
        None | Some(JsonText::Left) => None,
        Some(JsonText::Blank) => Some(Vec::new()),
        Some(JsonText::Text(text)) => field(e, "links_json", read_links(&text)),
    };
    let skills = skills(conn, body).await?;
    let skills = field(e, "skill_ids_json", skills).flatten();
    if !errors.is_empty() {
        return Err(errors.into_general_error());
    }
    Ok(Fields { title, description, status, logo, links, skills })
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
