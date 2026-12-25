//! Field checks the mentor serializers share (Django `utils/validators.py`
//! `validate_safe_text`, the LinkedIn pattern, the hours choice and the
//! preferred interest group list, serializers.py:98-566).

use platform::envelope::ApiResult;
use platform::form::{Body, CharSpec, NULL, REQUIRED};
use platform::py;
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::model::{HOURS, IG_UNAVAILABLE, MAX_PREFERRED_IGS, Tier};

/// `validate_safe_text`'s refusal of markup.
pub const SCRIPT: &str = "Value contains disallowed HTML/script content.";
/// `validate_safe_text`'s refusal of control characters.
pub const CONTROL: &str = "Value contains disallowed control characters.";
/// The LinkedIn pattern's refusal.
pub const LINKEDIN: &str =
    "Invalid LinkedIn profile URL format. It should be like https://www.linkedin.com/in/your-profile-name.";
/// `socials.linkedin` is `VARCHAR(60)`.
pub const LINKEDIN_MAX: usize = 60;
/// An empty or missing interest group list.
pub const NO_IGS: &str = "At least one preferred IG ID must be provided.";

/// Python's `\w`: a Unicode letter, digit or underscore.
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `chars[i..]` starts with `lit` (ASCII, case-insensitively).
fn at(chars: &[char], i: usize, lit: &str) -> bool {
    let n = lit.chars().count();
    chars.len() >= i + n && chars[i..i + n].iter().zip(lit.chars()).all(|(c, l)| c.to_ascii_lowercase() == l)
}

/// The first index from `i` that is not whitespace (`\s*`).
fn skip_space(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    i
}

/// Django's `_SCRIPT_INJECTION_PATTERN`, searched case-insensitively.
fn has_script(chars: &[char]) -> bool {
    (0..chars.len()).any(|i| {
        if chars[i] == '<' {
            let j = skip_space(chars, i + 1);
            return ["script", "iframe", "object", "embed"]
                .iter()
                .any(|tag| at(chars, j, tag) && chars.get(j + tag.len()).is_none_or(|c| !word(*c)));
        }
        for scheme in ["javascript", "vbscript"] {
            if at(chars, i, scheme) && chars.get(skip_space(chars, i + scheme.len())) == Some(&':') {
                return true;
            }
        }
        if at(chars, i, "data") {
            let j = skip_space(chars, i + 4);
            if chars.get(j) == Some(&':') && at(chars, skip_space(chars, j + 1), "text/html") {
                return true;
            }
        }
        if at(chars, i, "on") {
            let mut j = i + 2;
            while j < chars.len() && word(chars[j]) {
                j += 1;
            }
            return j > i + 2 && chars.get(skip_space(chars, j)) == Some(&'=');
        }
        false
    })
}

/// `validate_safe_text`: no markup or script schemes, no control characters.
///
/// ```
/// use mentors::form::safe_text;
/// assert!(safe_text("C# and a -- b; select a topic").is_ok());
/// assert!(safe_text("<Script>x").is_err());
/// assert!(safe_text("a onclick = b").is_err());
/// assert!(safe_text("JavaScript :x").is_err());
/// assert!(safe_text("tab\tok").is_ok());
/// assert!(safe_text("bell\u{7}").is_err());
/// ```
///
/// # Errors
/// Django's message.
pub fn safe_text(value: &str) -> Result<(), String> {
    let chars: Vec<char> = value.chars().collect();
    if has_script(&chars) {
        return Err(SCRIPT.into());
    }
    let control = |c: &char| matches!(*c as u32, 0x00..=0x08 | 0x0b | 0x0c | 0x0e..=0x1f | 0x7f);
    if chars.iter().any(control) {
        return Err(CONTROL.into());
    }
    Ok(())
}

/// The LinkedIn profile pattern (`re.match`, case-sensitive), and the
/// column's width (W4-MEN-33: Django accepted 255 characters and failed
/// the write past 60).
///
/// ```
/// use mentors::form::linkedin;
/// assert!(linkedin("https://www.linkedin.com/in/jane-doe/").is_ok());
/// assert!(linkedin("linkedin.com/in/x").is_ok());
/// assert!(linkedin("https://linkedin.com/in/").is_err());
/// assert!(linkedin("https://LinkedIn.com/in/x").is_err());
/// ```
///
/// # Errors
/// The pattern's message, or DRF's length message.
pub fn linkedin(value: &str) -> Result<(), String> {
    let rest = value.strip_prefix("https://").or_else(|| value.strip_prefix("http://")).unwrap_or(value);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let Some(path) = rest.strip_prefix("linkedin.com/in/") else { return Err(LINKEDIN.into()) };
    let allowed = |c: char| word(c) || "-._~:/?#[]@!$&'()*+,;=".contains(c);
    if path.is_empty() || !path.chars().all(allowed) {
        return Err(LINKEDIN.into());
    }
    if value.chars().count() > LINKEDIN_MAX {
        return Err(format!("Ensure this field has no more than {LINKEDIN_MAX} characters."));
    }
    Ok(())
}

/// DRF's `is_valid` start under the project's strict serializers
/// (`mulearnbackend/__init__.py`): a body that is not an object, then each
/// key outside `fields` as "Unknown field.".
///
/// ```
/// let body = platform::form::Body::from_json(serde_json::json!({"a": 1}).as_object().unwrap().clone());
/// assert!(mentors::form::strict(&body, &["a"]).is_ok() && mentors::form::strict(&body, &[]).is_err());
/// ```
///
/// # Errors
/// Those errors as `message`.
pub fn strict(body: &Body, fields: &[&str]) -> ApiResult<()> {
    body.shape_errors().or_else(|| body.unknown_fields(fields)).map_or(Ok(()), |e| Err(e.into_message_error()))
}

/// An optional free-text field (`CharField(required=False, allow_blank=True,
/// allow_null=..., max_length=max)` plus `validate_safe_text` on a
/// non-empty value).
///
/// # Errors
/// DRF's or the validator's message.
pub fn text(body: &Body, key: &str, max: usize, allow_null: bool) -> Result<Option<String>, String> {
    let spec = CharSpec { max_length: Some(max), allow_null, allow_blank: true, trim: true };
    let value = body.char(key, &spec, false)?;
    if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
        safe_text(v)?;
    }
    Ok(value)
}

/// A long optional text (`TextField`: blank and null allowed, no DRF cap),
/// then `validate_safe_text` and `enforce_max_length(value, max)` on a
/// non-empty value.
///
/// ```
/// use serde_json::json;
/// let body = |v| platform::form::Body::from_json(json!({ "d": v }).as_object().unwrap().clone());
/// assert_eq!(mentors::form::long_text(&body(json!(" hi ")), "d", 3), Ok(Some("hi".into())));
/// assert_eq!(
///     mentors::form::long_text(&body(json!("long")), "d", 3),
///     Err("Value exceeds maximum allowed length of 3 characters.".into())
/// );
/// ```
///
/// # Errors
/// DRF's or the validators' message.
pub fn long_text(body: &Body, key: &str, max: usize) -> Result<Option<String>, String> {
    let spec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };
    let value = body.char(key, &spec, false)?;
    if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
        safe_text(v)?;
        if v.chars().count() > max {
            return Err(format!("Value exceeds maximum allowed length of {max} characters."));
        }
    }
    Ok(value)
}

/// A DRF `ChoiceField` value: exactly one of `choices` (case counts).
///
/// ```
/// use serde_json::json;
/// assert_eq!(mentors::form::choice(&json!("ONLINE"), &["ONLINE"]), Ok("ONLINE"));
/// assert_eq!(mentors::form::choice(&json!("online"), &["ONLINE"]), Err("\"online\" is not a valid choice.".into()));
/// assert_eq!(mentors::form::choice(&json!(true), &["ONLINE"]), Err("\"True\" is not a valid choice.".into()));
/// ```
///
/// # Errors
/// DRF's choice message.
pub fn choice(v: &Value, choices: &[&'static str]) -> Result<&'static str, String> {
    let shown = py::to_str(v);
    choices.iter().find(|c| **c == shown).copied().ok_or_else(|| format!("\"{shown}\" is not a valid choice."))
}

/// The `hours` choice (`ChoiceField(allow_null=True)`): `None` when missing
/// or null.
///
/// ```
/// use serde_json::json;
/// assert_eq!(mentors::form::hours(Some(&json!("2-5"))), Ok(Some("2-5".into())));
/// assert_eq!(mentors::form::hours(Some(&json!(null))), Ok(None));
/// assert_eq!(mentors::form::hours(Some(&json!("9"))), Err("\"9\" is not a valid choice.".into()));
/// ```
///
/// # Errors
/// DRF's choice message.
pub fn hours(value: Option<&Value>) -> Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let shown = py::to_str(v);
            if HOURS.contains(&shown.as_str()) {
                Ok(Some(shown))
            } else {
                Err(format!("\"{shown}\" is not a valid choice."))
            }
        }
    }
}

/// The checks of a preferred interest group list after its type: one to
/// [`MAX_PREFERRED_IGS`] ids (W4-MEN-27), each safe text naming an active
/// group (`validate_preferred_ig_ids`).
///
/// # Errors
/// A failed query; the inner `Err` is the field's message.
pub async fn igs(conn: &mut MySqlConnection, items: &[Value]) -> sqlx::Result<Result<Vec<String>, String>> {
    if items.is_empty() {
        return Ok(Err(NO_IGS.into()));
    }
    if items.len() > MAX_PREFERRED_IGS {
        return Ok(Err(format!("You can select at most {MAX_PREFERRED_IGS} Interest Groups.")));
    }
    let ids: Vec<String> = items.iter().map(py::to_str).collect();
    let active = crate::igs::known(conn, &ids, true).await?;
    for id in &ids {
        if let Err(e) = safe_text(id) {
            return Ok(Err(e));
        }
        if !active.contains(&id.to_lowercase()) {
            return Ok(Err(IG_UNAVAILABLE.into()));
        }
    }
    Ok(Ok(ids))
}

/// A tier `ChoiceField` limited to `allowed`.
///
/// ```
/// use mentors::model::Tier;
/// use serde_json::json;
/// let ig = [Tier::Ig];
/// assert_eq!(mentors::form::tier(Some(&json!("IG_MENTOR")), &ig), Ok(Tier::Ig));
/// assert_eq!(mentors::form::tier(None, &ig), Err("This field is required.".into()));
/// assert_eq!(mentors::form::tier(Some(&json!("MENTOR")), &ig), Err("\"MENTOR\" is not a valid choice.".into()));
/// ```
///
/// # Errors
/// DRF's required, null or choice message.
pub fn tier(value: Option<&Value>, allowed: &[Tier]) -> Result<Tier, String> {
    match value {
        None => Err(REQUIRED.into()),
        Some(Value::Null) => Err(NULL.into()),
        Some(v) => {
            let shown = py::to_str(v);
            Tier::parse(&shown)
                .filter(|t| allowed.contains(t))
                .ok_or_else(|| format!("\"{shown}\" is not a valid choice."))
        }
    }
}

/// The `preferred_ig_ids` field when sent: `None` when missing, else the
/// checked list ([`igs`]); anything but a non-empty list is [`NO_IGS`], as
/// `validate_preferred_ig_ids` reads it.
///
/// # Errors
/// A failed query; the inner `Err` is the field's message.
pub async fn ig_field(
    conn: &mut MySqlConnection,
    body: &Body,
    key: &str,
) -> sqlx::Result<Option<Result<Vec<String>, String>>> {
    let items = match body.get(key) {
        None => return Ok(None),
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(s)) if body.is_form() && !s.is_empty() => {
            body.list(key).and_then(Result::ok).unwrap_or_default()
        }
        Some(_) => return Ok(Some(Err(NO_IGS.into()))),
    };
    Ok(Some(igs(conn, &items).await?))
}

/// An organisation the application may name.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Org {
    /// `organization.id`.
    pub id: String,
    /// `organization.title`.
    pub title: String,
    /// `organization.org_type`.
    pub org_type: String,
}

/// The `org` `PrimaryKeyRelatedField` over organisations of `types`
/// (`allow_null`): `Ok(None)` for null, `""` or a missing key.
///
/// # Errors
/// A failed query; the inner `Err` is DRF's message.
pub async fn org(
    conn: &mut MySqlConnection,
    value: Option<&Value>,
    types: &[&str],
) -> sqlx::Result<Result<Option<Org>, String>> {
    let pk = match value.map(|v| platform::form::pk_text(v, true)) {
        None | Some(Ok(None)) => return Ok(Ok(None)),
        Some(Err(e)) => return Ok(Err(e)),
        Some(Ok(Some(pk))) => pk,
    };
    let found: Option<Org> = sqlx::query_as("SELECT id, title, org_type FROM organization WHERE id = ?")
        .bind(&pk)
        .fetch_optional(conn)
        .await?;
    Ok(found
        .filter(|o| types.iter().any(|t| o.org_type.eq_ignore_ascii_case(t)))
        .map(Some)
        .ok_or_else(|| platform::form::no_such_pk(&pk)))
}

/// A field of a partial update: left out, or sent with a value that may
/// be empty (`null`, or a blank that clears it).
///
/// ```
/// use mentors::form::Sent;
/// let cleared: Sent<String> = Sent::Value(None);
/// assert!(cleared.is_sent() && cleared.get().is_none());
/// assert!(!Sent::<String>::Absent.is_sent());
/// assert_eq!(Sent::Value(Some(3)).get(), Some(&3));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Sent<T> {
    /// The key was not in the body.
    #[default]
    Absent,
    /// The key was sent; `None` clears the stored value.
    Value(Option<T>),
}

impl<T> Sent<T> {
    /// Whether the key was in the body.
    pub fn is_sent(&self) -> bool {
        matches!(self, Self::Value(_))
    }

    /// The sent value, if it was sent and not empty.
    pub fn get(&self) -> Option<&T> {
        match self {
            Self::Value(v) => v.as_ref(),
            Self::Absent => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_patterns_match_django() {
        for bad in ["< iframe src", "<embed>", "<object", "vbscript:", "data : text/html", "x onload=1", "ON_x ="] {
            assert_eq!(safe_text(bad), Err(SCRIPT.into()), "{bad}");
        }
        for ok in ["<scripts", "<b>bold</b>", "javascript", "on =", "data: text/plain", "button", "a = b", ""] {
            assert!(safe_text(ok).is_ok(), "{ok}");
        }
        assert_eq!(safe_text("a\u{0}b"), Err(CONTROL.into()));
        assert!(safe_text("line\nbreak\r").is_ok());
    }

    #[test]
    fn linkedin_needs_a_profile_path_and_fits_the_column() {
        assert!(linkedin("http://linkedin.com/in/a_b").is_ok());
        assert!(linkedin("https://www.linkedin.com/company/x").is_err());
        assert!(linkedin("https://www.linkedin.com/in/a b").is_err());
        let long = format!("https://www.linkedin.com/in/{}", "a".repeat(40));
        assert!(linkedin(&long).unwrap_err().contains("60"));
        assert_eq!(hours(None), Ok(None));
        assert!(hours(Some(&serde_json::json!(""))).is_err());
    }
}
