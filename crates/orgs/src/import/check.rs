//! The rows of an import checked one by one, in Django's order and with its
//! messages; a bad row fails alone (W3-ORG-11: Django checked the valid rows
//! together, so one title over 100 characters failed every row).
//!
//! 1. `title`, then `code`: present ("Missing title."), a valid field of
//!    the create ("Invalid title: ..."), not twice in the file and not in the
//!    database ("Duplicate title in excel: ...", "... in database: ...").
//!    Both compare folded (W3-ORG-11: the file's were exact). A row failing
//!    here is listed whole, with its error.
//! 2. `affiliation` (when sent), `district`, `org_type`: an existing
//!    affiliation title and district name, and one of the four types,
//!    compared folded and stored canonically (W3-ORG-9). A name two rows of
//!    the database share is refused as ambiguous (W3-ORG-11). A College
//!    needs an affiliation and any other type keeps none, as a create
//!    (W4-ORG-3). A row failing here is listed without its `affiliation`
//!    and `district`, as Django's.
//!
//! Every failed row of step 1 comes before those of step 2, as Django's.

use std::collections::{HashMap, HashSet};

use platform::form::{CharSpec, char_field};
use platform::py::{to_str, truthy};
use platform::search::fold;
use serde_json::{Value, json};

use super::sheet::Row;
use crate::institute::input::{CODE, Input, NO_AFFILIATION, TITLE};
use crate::kind::OrgType;

/// Stored rows found by name: folded name → `(id, stored name)` of each.
pub type Found = HashMap<String, Vec<(String, String)>>;

/// The rows found, as [`Found`].
///
/// ```
/// let f = orgs::import::check::found(vec![("1".into(), "CET".into()), ("2".into(), "cet".into())]);
/// assert_eq!(f["cet"].len(), 2);
/// ```
pub fn found(rows: Vec<(String, String)>) -> Found {
    let mut by_name = Found::new();
    for (id, name) in rows {
        by_name.entry(fold(&name)).or_default().push((id, name));
    }
    by_name
}

/// What the database holds for the file's names.
#[derive(Debug, Default)]
pub struct Known {
    /// Titles of organisations, folded.
    pub titles: HashSet<String>,
    /// Codes of organisations, folded.
    pub codes: HashSet<String>,
    /// Affiliations by title.
    pub affiliations: Found,
    /// Districts by name.
    pub districts: Found,
}

/// The result of a file.
#[derive(Debug, Default, PartialEq)]
pub struct Checked {
    /// The organisations to create.
    pub inputs: Vec<Input>,
    /// Django's `Success` rows of those.
    pub success: Vec<Value>,
    /// Django's `Failed` rows.
    pub failed: Vec<Value>,
}

/// One row that passed step 1.
#[derive(Debug)]
pub struct Named {
    row: Row,
    title: String,
    code: String,
}

/// A row with its error.
fn failed(mut row: Row, error: &str) -> Value {
    row.insert("error".to_owned(), json!(error));
    Value::Object(row)
}

/// One text field of a row: its value, or the row's error.
fn text(row: &Row, key: &str, spec: &CharSpec, label: &str) -> Result<String, String> {
    let value = row.get(key).unwrap_or(&Value::Null);
    if !truthy(value) {
        return Err(format!("Missing {label}."));
    }
    match char_field(value, spec) {
        Ok(Some(text)) => Ok(text),
        Ok(None) => Err(format!("Missing {label}.")),
        Err(message) => Err(format!("Invalid {label}: {message}")),
    }
}

/// The texts step 1 reads from `rows`, as the lookups need them: titles
/// and codes, each cleaned.
pub fn names(rows: &[Row]) -> (Vec<String>, Vec<String>) {
    let titles = rows.iter().filter_map(|r| text(r, "title", &TITLE, "title").ok()).collect();
    let codes = rows.iter().filter_map(|r| text(r, "code", &CODE, "code").ok()).collect();
    (titles, codes)
}

/// Step 1 over `rows`: the rows that pass, and the failed rows.
pub fn step_one(rows: Vec<Row>, known: &Known) -> (Vec<Named>, Vec<Value>) {
    let (mut titles, mut codes) = (HashSet::new(), HashSet::new());
    let (mut named, mut bad) = (Vec::new(), Vec::new());
    for row in rows {
        let shown = |key: &str| to_str(row.get(key).unwrap_or(&Value::Null));
        let title = match text(&row, "title", &TITLE, "title") {
            Ok(t) if titles.contains(&fold(&t)) => Err(format!("Duplicate title in excel: {}", shown("title"))),
            Ok(t) if known.titles.contains(&fold(&t)) => {
                Err(format!("Duplicate title in database: {}", shown("title")))
            }
            other => other,
        };
        let title = match title {
            Ok(t) => t,
            Err(e) => {
                bad.push(failed(row, &e));
                continue;
            }
        };
        titles.insert(fold(&title));
        let code = match text(&row, "code", &CODE, "code") {
            Ok(c) if codes.contains(&fold(&c)) => Err(format!("Duplicate code in excel: {}", shown("code"))),
            Ok(c) if known.codes.contains(&fold(&c)) => Err(format!("Duplicate code in database: {}", shown("code"))),
            other => other,
        };
        match code {
            Ok(code) => {
                codes.insert(fold(&code));
                named.push(Named { row, title, code });
            }
            Err(e) => bad.push(failed(row, &e)),
        }
    }
    (named, bad)
}

/// The texts step 2 looks up: affiliation titles and district names.
pub fn places(named: &[Named]) -> (Vec<String>, Vec<String>) {
    let sent = |key: &str| -> Vec<String> {
        named.iter().filter_map(|n| n.row.get(key).filter(|v| truthy(v)).map(to_str)).collect()
    };
    (sent("affiliation"), sent("district"))
}

/// The one stored row `value` names in `found`, or the row's error.
fn one<'a>(found: &'a Found, value: &Value, label: &str) -> Result<&'a (String, String), String> {
    let shown = to_str(value);
    let rows = if truthy(value) { found.get(&fold(&shown)).map(Vec::as_slice).unwrap_or_default() } else { &[] };
    match rows {
        [one] => Ok(one),
        [] => Err(format!("Invalid {label}: {shown}")),
        _ => Err(format!("Ambiguous {label}: {shown}")),
    }
}

/// Step 2 of one row: its input and `Success` row.
fn step_two(named: &Named, known: &Known) -> Result<(Input, Value), String> {
    let get = |key: &str| named.row.get(key).cloned().unwrap_or(Value::Null);
    let affiliation = get("affiliation");
    let affiliation =
        if truthy(&affiliation) { Some(one(&known.affiliations, &affiliation, "affiliation")?) } else { None };
    let district = one(&known.districts, &get("district"), "district")?;
    let sent_type = get("org_type");
    let kind =
        OrgType::parse(&to_str(&sent_type)).ok_or_else(|| format!("Invalid org_type: {}", to_str(&sent_type)))?;
    let affiliation = match (kind, affiliation) {
        (OrgType::College, None) => return Err(NO_AFFILIATION.to_owned()),
        (OrgType::College, some) => some,
        _ => None,
    };
    let success = json!({
        "title": named.title,
        "code": named.code,
        "org_type": kind.as_str(),
        "affiliation": affiliation.map(|(_, title)| title),
        "district": district.1,
    });
    let input = Input {
        title: named.title.clone(),
        code: named.code.clone(),
        kind,
        affiliation: affiliation.map(|(id, _)| id.clone()),
        district: district.0.clone(),
    };
    Ok((input, success))
}

/// Step 2 over the rows that passed step 1, after `failed` of step 1.
pub fn step_two_all(named: Vec<Named>, known: &Known, failed_first: Vec<Value>) -> Checked {
    let mut out = Checked { failed: failed_first, ..Checked::default() };
    for n in named {
        match step_two(&n, known) {
            Ok((input, success)) => {
                out.inputs.push(input);
                out.success.push(success);
            }
            Err(e) => {
                let mut row = n.row;
                row.shift_remove("affiliation");
                row.shift_remove("district");
                out.failed.push(failed(row, &e));
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
