//! `ProblemStatementWriteSerializer` and `AdminProblemStatementWriteSerializer`:
//! the create and partial-edit bodies. Errors go in `message`, keyed by
//! field in the serializer's order.

use chrono::NaiveDateTime;
use platform::envelope::ApiError;
use platform::form::{Body, CharSpec, Errors, NULL, char_field, datetime_field, list_items};
use serde_json::{Value, json};

/// The most skills a statement lists.
pub const MAX_SKILLS: usize = 15;

const WRITE_KEYS: [&str; 5] = ["title", "description", "category", "skills", "deadline"];
const ADMIN_KEYS: [&str; 8] =
    ["title", "description", "category", "skills", "deadline", "muid", "company_id", "community_id"];

const TITLE: CharSpec = CharSpec::text(150);
const DESCRIPTION: CharSpec = CharSpec::text(20000);
const CATEGORY: CharSpec = CharSpec::text(100);
const SKILL: CharSpec = CharSpec::text(50);
const MUID: CharSpec = CharSpec::optional(100);
const LINK_ID: CharSpec = CharSpec::optional(36);

/// `deadline` as sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deadline {
    /// Left out.
    Keep,
    /// `null`: no deadline.
    Clear,
    /// A time (naive UTC), in the future.
    At(NaiveDateTime),
}

/// An admin's `company_id` or `community_id` as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkField {
    /// Left out.
    Left,
    /// Blank: "not provided" on an edit, no link on a create.
    Blank,
    /// `null`: unlink.
    Null,
    /// An id (trimmed).
    Id(String),
}

impl LinkField {
    /// The id, when one is sent.
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Id(id) => Some(id),
            _ => None,
        }
    }
}

/// A valid body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields {
    /// `title`, when sent.
    pub title: Option<String>,
    /// `description`, when sent.
    pub description: Option<String>,
    /// `category`, when sent.
    pub category: Option<String>,
    /// `skills`, cleaned, when sent.
    pub skills: Option<Vec<String>>,
    /// `deadline`.
    pub deadline: Deadline,
    /// The admin's `muid`, when sent (`""` for null or blank: clear it).
    pub muid: Option<String>,
    /// The admin's `company_id`.
    pub company_id: LinkField,
    /// The admin's `community_id`.
    pub community_id: LinkField,
}

impl Fields {
    /// Any of `EDITABLE_FIELDS` was sent.
    pub fn edits_content(&self) -> bool {
        self.title.is_some()
            || self.description.is_some()
            || self.category.is_some()
            || self.skills.is_some()
            || self.deadline != Deadline::Keep
    }
}

/// `_clean_skills`: trimmed, blanks and repeats (ignoring case) dropped.
///
/// ```
/// use projects::statements::clean_skills;
/// let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
/// assert_eq!(clean_skills(s(&[" Rust", "rust", "", "Go "])), Ok(s(&["Rust", "Go"])));
/// assert_eq!(clean_skills((0..16).map(|i| i.to_string()).collect()), Err("At most 15 skills are allowed.".into()));
/// ```
///
/// # Errors
/// More than [`MAX_SKILLS`] remain.
pub fn clean_skills(skills: Vec<String>) -> Result<Vec<String>, String> {
    let mut seen = Vec::new();
    let mut cleaned = Vec::new();
    for skill in skills {
        let skill = platform::py::strip(&skill).to_owned();
        let folded = skill.to_lowercase();
        if !skill.is_empty() && !seen.contains(&folded) {
            seen.push(folded);
            cleaned.push(skill);
        }
    }
    if cleaned.len() > MAX_SKILLS {
        return Err(format!("At most {MAX_SKILLS} skills are allowed."));
    }
    Ok(cleaned)
}

/// A `CharField` with a `min_length`.
fn text(body: &Body, key: &str, spec: &CharSpec, min: usize, required: bool) -> Result<Option<String>, Value> {
    let value = body.char(key, spec, required).map_err(|m| json!([m]))?;
    match value {
        Some(v) if v.chars().count() < min => Err(json!([format!("Ensure this field has at least {min} characters.")])),
        v => Ok(v),
    }
}

/// The `skills` `ListField(child=CharField(max_length=50))`, then
/// `validate_skills`.
fn skills(body: &Body) -> Result<Option<Vec<String>>, Value> {
    let Some(items) = body.list("skills") else { return Ok(None) };
    let items = items.map_err(|m| json!([m]))?;
    let values = list_items(&items, |v| char_field(v, &SKILL))?;
    clean_skills(values.into_iter().flatten().collect()).map(Some).map_err(|m| json!([m]))
}

/// `deadline` (`allow_null`), then `validate_deadline` against `now`.
fn deadline(body: &Body, now: NaiveDateTime) -> Result<Deadline, Value> {
    match body.get("deadline") {
        None => Ok(Deadline::Keep),
        Some(Value::Null) => Ok(Deadline::Clear),
        Some(Value::String(s)) if s.is_empty() && body.is_form() => Ok(Deadline::Clear),
        Some(v) => match datetime_field(v) {
            Ok(t) if t <= now => Err(json!(["Deadline must be in the future."])),
            Ok(t) => Ok(Deadline::At(t)),
            Err(m) => Err(json!([m])),
        },
    }
}

/// An admin's optional, nullable `CharField` (`muid`, `company_id`, `community_id`).
fn nullable(body: &Body, key: &str, spec: &CharSpec) -> Result<LinkField, Value> {
    match body.get(key) {
        None => Ok(LinkField::Left),
        Some(Value::Null) => Ok(LinkField::Null),
        Some(v) => match char_field(v, spec).map_err(|m| json!([m]))? {
            Some(s) if !s.is_empty() => Ok(LinkField::Id(s)),
            _ => Ok(LinkField::Blank),
        },
    }
}

fn keep<T>(errors: &mut Errors, key: &str, r: Result<T, Value>) -> Option<T> {
    r.map_err(|e| errors.set(key, e)).ok()
}

/// The body of a create (`partial` false) or an edit, the admin's serializer
/// when `admin`.
///
/// # Errors
/// The serializer's errors in `message`.
pub fn read(body: &Body, admin: bool, partial: bool, now: NaiveDateTime) -> Result<Fields, ApiError> {
    let keys: &[&str] = if admin { &ADMIN_KEYS } else { &WRITE_KEYS };
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(keys)) {
        return Err(e.into_message_error());
    }
    let required = !partial;
    let mut e = Errors::default();
    let title = keep(&mut e, "title", text(body, "title", &TITLE, 5, required)).flatten();
    let description = keep(&mut e, "description", text(body, "description", &DESCRIPTION, 20, required)).flatten();
    let category = keep(&mut e, "category", text(body, "category", &CATEGORY, 0, required)).flatten();
    let skills = keep(&mut e, "skills", skills(body)).flatten();
    let deadline = keep(&mut e, "deadline", deadline(body, now)).unwrap_or(Deadline::Keep);
    let (mut muid, mut company_id, mut community_id) = (None, LinkField::Left, LinkField::Left);
    if admin {
        muid = match keep(&mut e, "muid", nullable(body, "muid", &MUID)) {
            Some(LinkField::Id(m)) => Some(m),
            Some(LinkField::Null | LinkField::Blank) => Some(String::new()),
            _ => None,
        };
        company_id = keep(&mut e, "company_id", nullable(body, "company_id", &LINK_ID)).unwrap_or(LinkField::Left);
        community_id =
            keep(&mut e, "community_id", nullable(body, "community_id", &LINK_ID)).unwrap_or(LinkField::Left);
    }
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    if company_id.id().is_some() && community_id.id().is_some() {
        e.add("non_field_errors", "Send either company_id or community_id, not both.");
        return Err(e.into_message_error());
    }
    Ok(Fields { title, description, category, skills, deadline, muid, company_id, community_id })
}

/// `InteractionWriteSerializer`: an optional `status`, "Trying" only.
///
/// # Errors
/// The serializer's errors in `message`.
pub fn interaction(body: &Body) -> Result<(), ApiError> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&["status"])) {
        return Err(e.into_message_error());
    }
    let message = match body.get("status") {
        None => return Ok(()),
        Some(Value::String(s)) if s.is_empty() && body.is_form() => return Ok(()),
        Some(Value::String(s)) if s == "Trying" => return Ok(()),
        Some(Value::Null) => NULL.to_owned(),
        Some(v) => format!("\"{}\" is not a valid choice.", platform::py::to_str(v)),
    };
    let mut e = Errors::default();
    e.add("status", message);
    Err(e.into_message_error())
}

/// `SubmissionWriteSerializer`: a required `submission_url`, then
/// `validate_safe_url`.
///
/// # Errors
/// The serializer's errors in `message`.
pub fn submission(body: &Body) -> Result<String, ApiError> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&["submission_url"])) {
        return Err(e.into_message_error());
    }
    let checked = body.char("submission_url", &CharSpec::text(crate::safe_url::MAX_LEN), true).and_then(|url| {
        let url = url.unwrap_or_default();
        crate::safe_url::validate_safe_url(&url, crate::safe_url::MAX_LEN, crate::safe_url::SUBMISSION_EXAMPLE)
    });
    checked.map_err(|m| {
        let mut e = Errors::default();
        e.add("submission_url", m);
        e.into_message_error()
    })
}

#[cfg(test)]
#[path = "form_tests.rs"]
mod tests;
