//! The company body of `register/` and `profile/` (`CompanyRegisterSerializer`
//! and `CompanyUpdateSerializer`, serializers.py:37-282).
//!
//! Fields are read in the serializers' order, each with its model column's
//! DRF rules; the project's strict serializers refuse any other key first
//! (mulearnbackend/__init__.py). Registration requires `name`,
//! `description` and `verification_document_url`; an update takes any
//! subset. After the fields, the address must hold together: a district
//! must lie in the state and the country sent with it.
//!
//! Differences: links must be `http(s)` (W4-COM-28) and links and JSON
//! fields have byte caps (W4-COM-12); see [`checks`].

pub mod checks;

use platform::form::{Body, CharSpec, Errors, REQUIRED, integer_field, primary_key_field};
use platform::sql::Arg;
use serde_json::Value;
use sqlx::MySqlConnection;

use checks::ListRule;

/// Which serializer reads the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `CompanyRegisterSerializer`: create.
    Register,
    /// `CompanyUpdateSerializer`: a partial update.
    Update,
}

/// Extra checks of a text field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    None,
    Description,
    Culture,
    Pitch,
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Text(CharSpec, Check),
    Link,
    Pk(&'static str),
    Year,
    Json(ListRule),
}

const fn text(max: usize) -> Kind {
    Kind::Text(CharSpec::optional(max), Check::None)
}

const LONG: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: true, trim: true };

/// Every field, in the serializers' order.
const FIELDS: [(&str, Kind); 24] = [
    ("name", Kind::Text(CharSpec::text(75), Check::None)),
    ("logo", Kind::Link),
    ("description", Kind::Text(CharSpec { max_length: None, ..CharSpec::text(0) }, Check::Description)),
    ("short_pitch", Kind::Text(CharSpec::optional(900), Check::Pitch)),
    ("industry_sector", text(75)),
    ("website_link", Kind::Link),
    ("email", text(100)),
    ("location", text(150)),
    ("district_id", Kind::Pk("district")),
    ("state_id", Kind::Pk("state")),
    ("country_id", Kind::Pk("country")),
    ("legal_name", text(150)),
    ("registration_number", text(100)),
    ("tax_id", text(100)),
    ("company_size", text(50)),
    ("linkedin_url", Kind::Link),
    ("verification_document_url", Kind::Link),
    ("founded_year", Kind::Year),
    ("remote_policy", text(20)),
    ("culture_text", Kind::Text(LONG, Check::Culture)),
    ("tech_stack", Kind::Json(ListRule::Any)),
    ("perks", Kind::Json(ListRule::Perks)),
    ("testimonials", Kind::Json(ListRule::Testimonials)),
    ("gallery", Kind::Json(ListRule::Gallery)),
];

/// The body's field names, in order (also the columns, and the keys of the
/// write responses).
pub const NAMES: [&str; 24] = {
    let mut names = [""; 24];
    let mut i = 0;
    while i < 24 {
        names[i] = FIELDS[i].0;
        i += 1;
    }
    names
};

/// The unique-name refusal (DRF's `UniqueValidator` on `name`).
pub const NAME_TAKEN: &str = "company with this name already exists.";

/// One clean field.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The field and its column.
    pub name: &'static str,
    /// The clean value.
    pub value: Value,
    /// A JSON column.
    pub json: bool,
}

/// The clean fields the body sent, in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Clean(pub Vec<Field>);

impl Clean {
    /// The clean value of `name`, when sent.
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.iter().find(|f| f.name == name).map(|f| &f.value)
    }

    /// The text of `name`, when sent and not null.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(Value::as_str)
    }

    /// `column = ?` terms and their values, for an `INSERT … SET` or an
    /// `UPDATE … SET`.
    ///
    /// ```
    /// use companies::form::{Clean, Field};
    /// use serde_json::json;
    /// let c = Clean(vec![
    ///     Field { name: "name", value: json!("Acme"), json: false },
    ///     Field { name: "perks", value: json!(["x"]), json: true },
    /// ]);
    /// let (terms, args) = c.assignments();
    /// assert_eq!(terms, ["name = ?", "perks = CAST(? AS JSON)"]);
    /// assert_eq!(args.len(), 2);
    /// ```
    pub fn assignments(&self) -> (Vec<String>, Vec<Arg>) {
        self.0
            .iter()
            .map(|f| {
                let term = if f.json { format!("{} = CAST(? AS JSON)", f.name) } else { format!("{} = ?", f.name) };
                let arg = match &f.value {
                    Value::Null => Arg::MaybeStr(None),
                    Value::String(s) if !f.json => Arg::MaybeStr(Some(s.clone())),
                    other => Arg::MaybeStr(Some(other.to_string())),
                };
                (term, arg)
            })
            .unzip()
    }
}

/// Whether `mode` requires `name`.
///
/// ```
/// use companies::form::{Mode, required};
/// assert!(required(Mode::Register, "verification_document_url"));
/// assert!(!required(Mode::Update, "name"));
/// assert!(!required(Mode::Register, "logo"));
/// ```
pub fn required(mode: Mode, name: &str) -> bool {
    mode == Mode::Register && matches!(name, "name" | "description" | "verification_document_url")
}

/// One text field's clean value and its extra check.
fn text_value(body: &Body, name: &str, spec: &CharSpec, check: Check) -> Result<Value, String> {
    let Some(value) = body.char(name, spec, false)? else { return Ok(Value::Null) };
    match check {
        Check::Description => checks::at_most(&value, 5000, "Description must not exceed 5000 characters.")?,
        Check::Culture => checks::at_most(&value, 3000, "Culture text must not exceed 3000 characters.")?,
        Check::Pitch => checks::short_pitch(&value)?,
        Check::None => {}
    }
    Ok(Value::String(value))
}

/// A link field: text, then `http(s)` when not empty. The registration's
/// document link may be neither null nor blank (`URLField(required=True)`).
fn link_value(body: &Body, name: &str, strict: bool) -> Result<Value, String> {
    let spec = if strict { CharSpec { max_length: None, ..CharSpec::text(0) } } else { LONG };
    let Some(value) = body.char(name, &spec, false)? else { return Ok(Value::Null) };
    if !value.is_empty() {
        checks::url(&value)?;
    }
    Ok(Value::String(value))
}

/// Reads the fields of `body`: the clean fields, or DRF's field errors.
/// `own_id` is the company being updated, which may keep its own name.
///
/// # Errors
/// A failed query.
pub async fn read(
    conn: &mut MySqlConnection,
    body: &Body,
    mode: Mode,
    own_id: Option<&str>,
) -> sqlx::Result<Result<Clean, Errors>> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&NAMES)) {
        return Ok(Err(e));
    }
    let mut clean = Clean::default();
    let mut errors = Errors::default();
    for (name, kind) in FIELDS {
        let Some(raw) = body.get(name) else {
            if required(mode, name) {
                errors.add(name, REQUIRED);
            }
            continue;
        };
        let value = match kind {
            Kind::Text(spec, check) => text_value(body, name, &spec, check),
            Kind::Link => link_value(body, name, required(mode, name)),
            Kind::Pk(table) => match primary_key_field(&mut *conn, table, raw, true).await? {
                Ok(id) => Ok(id.map_or(Value::Null, Value::String)),
                Err(e) => Err(e),
            },
            Kind::Year => year(body, raw),
            Kind::Json(rule) => checks::json_input(raw, body.is_form()).and_then(|v| checks::json_list(rule, &v)),
        };
        match value {
            Ok(v) if name == "name" && name_taken(conn, v.as_str(), own_id).await? => errors.add(name, NAME_TAKEN),
            Ok(v) => clean.0.push(Field { name, value: v, json: matches!(kind, Kind::Json(_)) }),
            Err(e) => errors.add(name, e),
        }
    }
    if !errors.is_empty() {
        return Ok(Err(errors));
    }
    Ok(match address(conn, &clean).await? {
        Some(message) => {
            let mut e = Errors::default();
            e.add("district_id", message);
            Err(e)
        }
        None => Ok(clean),
    })
}

/// `founded_year`: a `PositiveSmallIntegerField`, null allowed (and a form's
/// empty text is null).
fn year(body: &Body, raw: &Value) -> Result<Value, String> {
    if raw.is_null() || (body.is_form() && raw.as_str() == Some("")) {
        return Ok(Value::Null);
    }
    integer_field(raw, Some(0), Some(32767)).map(Value::from)
}

async fn name_taken(conn: &mut MySqlConnection, name: Option<&str>, own_id: Option<&str>) -> sqlx::Result<bool> {
    let Some(name) = name else { return Ok(false) };
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM company WHERE name = ? AND id <> ? LIMIT 1")
        .bind(name)
        .bind(own_id.unwrap_or(""))
        .fetch_optional(conn)
        .await?;
    Ok(found.is_some())
}

/// The serializers' `validate`: a district sent with a state or a country
/// must lie in them.
async fn address(conn: &mut MySqlConnection, clean: &Clean) -> sqlx::Result<Option<&'static str>> {
    let Some(district) = clean.text("district_id") else { return Ok(None) };
    let (state, country) = (clean.text("state_id"), clean.text("country_id"));
    if state.is_none() && country.is_none() {
        return Ok(None);
    }
    let found: Option<(String, String)> = sqlx::query_as(
        "SELECT z.state_id, s.country_id FROM district d JOIN zone z ON z.id = d.zone_id
         JOIN state s ON s.id = z.state_id WHERE d.id = ?",
    )
    .bind(district)
    .fetch_optional(conn)
    .await?;
    Ok(mismatch(found.as_ref().map(|(s, c)| (s.as_str(), c.as_str())), state, country))
}

/// The refusal of a district whose `(state, country)` is `found` (none: no
/// zone) when sent with `state` and `country`.
///
/// ```
/// use companies::form::mismatch;
/// assert_eq!(mismatch(Some(("s1", "c1")), Some("s1"), Some("c1")), None);
/// assert_eq!(mismatch(Some(("s1", "c1")), Some("s2"), Some("c2")),
///            Some("The selected district does not belong to the selected state."));
/// assert_eq!(mismatch(Some(("s1", "c1")), None, Some("c2")),
///            Some("The selected district does not belong to the selected country."));
/// ```
pub fn mismatch(found: Option<(&str, &str)>, state: Option<&str>, country: Option<&str>) -> Option<&'static str> {
    if let Some(state) = state
        && found.is_none_or(|(s, _)| s != state)
    {
        return Some("The selected district does not belong to the selected state.");
    }
    if let Some(country) = country
        && found.is_none_or(|(_, c)| c != country)
    {
        return Some("The selected district does not belong to the selected country.");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::test_body as body;

    #[test]
    fn the_names_follow_the_serializer() {
        assert_eq!(NAMES[0], "name");
        assert_eq!(NAMES[16], "verification_document_url");
        assert_eq!(NAMES[23], "gallery");
    }

    #[test]
    fn text_checks_apply() {
        let b = body(json!({"description": "x".repeat(5001), "culture_text": "", "short_pitch": null}));
        let spec = CharSpec { max_length: None, ..CharSpec::text(0) };
        assert_eq!(
            text_value(&b, "description", &spec, Check::Description),
            Err("Description must not exceed 5000 characters.".into())
        );
        assert_eq!(text_value(&b, "culture_text", &LONG, Check::Culture), Ok(json!("")));
        assert_eq!(text_value(&b, "short_pitch", &CharSpec::optional(900), Check::Pitch), Ok(Value::Null));
    }

    #[test]
    fn links_must_be_http_and_the_document_is_required() {
        let b = body(json!({"logo": "javascript:x", "website_link": "", "verification_document_url": ""}));
        assert_eq!(link_value(&b, "logo", false), Err("Enter a valid URL.".into()));
        assert_eq!(link_value(&b, "website_link", false), Ok(json!("")));
        assert_eq!(link_value(&b, "verification_document_url", true), Err("This field may not be blank.".into()));
        assert_eq!(link_value(&b, "verification_document_url", false), Ok(json!("")));
    }

    #[test]
    fn years_are_small_and_positive() {
        let b = body(json!({}));
        assert_eq!(year(&b, &json!(1999)), Ok(json!(1999)));
        assert_eq!(year(&b, &json!(null)), Ok(Value::Null));
        assert!(year(&b, &json!(-1)).is_err());
        assert!(year(&b, &json!(40000)).is_err());
        assert!(year(&b, &json!("")).is_err());
    }

    #[test]
    fn a_district_without_a_zone_matches_nothing() {
        assert_eq!(
            mismatch(None, Some("s"), None),
            Some("The selected district does not belong to the selected state.")
        );
        assert_eq!(mismatch(None, None, None), None);
    }

    #[test]
    fn json_values_bind_as_text() {
        let c = Clean(vec![
            Field { name: "tech_stack", value: Value::Null, json: true },
            Field { name: "founded_year", value: json!(2001), json: false },
        ]);
        let (_, args) = c.assignments();
        assert_eq!(args, [Arg::MaybeStr(None), Arg::MaybeStr(Some("2001".into()))]);
        assert_eq!(c.text("tech_stack"), None);
    }
}
