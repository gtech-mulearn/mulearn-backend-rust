//! The body of an organisation create or edit
//! (`InstitutionCreateUpdateSerializer`): every field, both times (Django's
//! edit is not partial). Errors keep the serializer's field order and
//! messages:
//!
//! - `title`: trimmed, 1 to 100 characters.
//! - `code`: trimmed, 1 to 12 characters, no other organisation's code
//!   (compared folded, as the unique key compares) ([`CODE_TAKEN`]).
//! - `org_type`: one of the four types ([`OrgType::parse`]), stored
//!   canonically; any other text is [`BAD_TYPE`] (W3-ORG-9: Django took any
//!   text). A College needs an existing `affiliation` ([`NO_AFFILIATION`],
//!   on `org_type`, as Django's `validate_org_type`).
//! - `affiliation`: when sent, an affiliation id (DRF's primary-key
//!   messages); only a College keeps it (W3-ORG-9: Django matched `College`
//!   exactly, and an edit without the field kept the old affiliation).
//! - `district`: a district id ([`NO_DISTRICT`]).
//!
//! The affiliation and district rows found are read `FOR SHARE`, so neither
//! can be deleted before the write commits.

use platform::form::{Body, CharSpec, Errors, primary_key_field};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::kind::{BAD_TYPE, OrgType};

/// `title` (`CharField(max_length=100)`).
pub const TITLE: CharSpec = CharSpec::text(100);
/// `code` (`CharField(max_length=12, unique=True)`).
pub const CODE: CharSpec = CharSpec::text(12);
/// `org_type` (`CharField(max_length=25)`).
pub const KIND: CharSpec = CharSpec::text(25);
/// `district` (`serializers.CharField(required=True)`).
pub const DISTRICT: CharSpec = CharSpec { max_length: None, ..CharSpec::text(0) };

/// A code another organisation holds (DRF's `UniqueValidator`).
pub const CODE_TAKEN: &str = "organization with this code already exists.";
/// A College without an existing affiliation.
pub const NO_AFFILIATION: &str = "Invalid organization affiliation";
/// An unknown district.
pub const NO_DISTRICT: &str = "Invalid district";

/// A checked body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// `title`.
    pub title: String,
    /// `code`.
    pub code: String,
    /// `org_type`.
    pub kind: OrgType,
    /// `affiliation_id`: a College's affiliation, `None` for other types.
    pub affiliation: Option<String>,
    /// `district_id`.
    pub district: String,
}

impl Input {
    /// The audited fields.
    ///
    /// ```
    /// use orgs::institute::input::Input;
    /// use orgs::kind::OrgType;
    /// let input = Input { title: "T".into(), code: "C".into(), kind: OrgType::School, affiliation: None, district: "d".into() };
    /// assert_eq!(
    ///     input.audited(),
    ///     serde_json::json!({"title": "T", "code": "C", "org_type": "School", "affiliation_id": null, "district_id": "d"})
    /// );
    /// ```
    pub fn audited(&self) -> Value {
        audited(&self.title, &self.code, self.kind.as_str(), self.affiliation.as_deref(), Some(&self.district))
    }
}

/// The audited fields of a stored organisation.
pub fn audited(title: &str, code: &str, org_type: &str, affiliation: Option<&str>, district: Option<&str>) -> Value {
    json!({"title": title, "code": code, "org_type": org_type, "affiliation_id": affiliation, "district_id": district})
}

/// `field`'s error, when there is one, goes to `errors`.
fn keep<T>(errors: &mut Errors, field: &str, result: Result<T, String>) -> Option<T> {
    result.map_err(|message| errors.add(field, message)).ok()
}

/// The type `org_type` names, or [`BAD_TYPE`].
///
/// ```
/// use orgs::institute::input::kind_of;
/// use orgs::kind::OrgType;
/// assert_eq!(kind_of("college"), Ok(OrgType::College));
/// assert_eq!(kind_of("University"), Err("Invalid organization type".to_owned()));
/// ```
///
/// # Errors
/// [`BAD_TYPE`].
pub fn kind_of(org_type: &str) -> Result<OrgType, String> {
    OrgType::parse(org_type).ok_or_else(|| BAD_TYPE.to_owned())
}

/// Whether an organisation other than `editing` holds `code`.
async fn code_taken(conn: &mut MySqlConnection, code: &str, editing: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM organization WHERE code = ? AND id <> ?)")
        .bind(code)
        .bind(editing)
        .fetch_one(conn)
        .await
}

/// Whether district `id` exists, read `FOR SHARE`.
async fn district_exists(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<bool> {
    let found: Option<String> =
        sqlx::query_scalar("SELECT id FROM district WHERE id = ? FOR SHARE").bind(id).fetch_optional(conn).await?;
    Ok(found.is_some())
}

/// Checks `body` for a create (`editing` empty) or an edit of organisation
/// `editing`, whose own code it may keep.
///
/// # Errors
/// A failed query; the field errors are the inner `Err`.
pub async fn read(conn: &mut MySqlConnection, body: &Body, editing: &str) -> sqlx::Result<Result<Input, Errors>> {
    if let Some(errors) = body.shape_errors() {
        return Ok(Err(errors));
    }
    let mut errors = Errors::default();
    let title = keep(&mut errors, "title", body.char("title", &TITLE, true)).flatten();
    let mut code = keep(&mut errors, "code", body.char("code", &CODE, true)).flatten();
    if let Some(taken) = &code
        && code_taken(conn, taken, editing).await?
    {
        errors.add("code", CODE_TAKEN);
        code = None;
    }
    let text = keep(&mut errors, "org_type", body.char("org_type", &KIND, true)).flatten();
    let kind = text.and_then(|t| keep(&mut errors, "org_type", kind_of(&t)));
    let affiliation = match body.get("affiliation") {
        None => Ok(None),
        Some(v) => primary_key_field(&mut *conn, "org_affiliation", v, true).await?,
    };
    if kind == Some(OrgType::College) && !matches!(affiliation, Ok(Some(_))) {
        errors.add("org_type", NO_AFFILIATION);
    }
    let affiliation = keep(&mut errors, "affiliation", affiliation).flatten();
    let mut district = keep(&mut errors, "district", body.char("district", &DISTRICT, true)).flatten();
    if let Some(id) = &district
        && !district_exists(conn, id).await?
    {
        errors.add("district", NO_DISTRICT);
        district = None;
    }
    let (Some(title), Some(code), Some(kind), Some(district), true) = (title, code, kind, district, errors.is_empty())
    else {
        return Ok(Err(errors));
    };
    let affiliation = affiliation.filter(|_| kind == OrgType::College);
    Ok(Ok(Input { title, code, kind, affiliation, district }))
}
