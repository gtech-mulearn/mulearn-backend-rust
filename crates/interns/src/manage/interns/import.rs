//! `GET interns/import/template/` and `POST interns/import/` (Django
//! `ManageInternBulkImportTemplateAPIView`, `ManageInternBulkImportAPI`).
//!
//! Each row onboards or promotes one person through
//! [`membership::import`] in its own transaction, as Django does; a refused
//! row is listed with its reason and the rest go on. The file is read
//! within [`crate::sheet`]'s limits (W4-INT-8); the people and teams it
//! names are read in one query each. A person named twice (by μID, in any
//! case) is refused the second time (W4-INT-23).

use std::collections::{HashMap, HashSet};

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::sheet::Sheet;
use platform::sql::fetch_in;
use serde_json::{Value, json};

use crate::InternsState;
use crate::manage::Scope;
use crate::membership::{self, Changed, Error, Outcome};
use crate::sheet::{self, Row};

/// The template's file name.
pub const FILE_NAME: &str = "intern_bulk_import_template.xlsx";
/// The upload's multipart field.
pub const FIELD: &str = "excel_file";

/// `GET interns/import/template/`: the Interns headers and the active teams
/// the caller may import into (a Lead: their own).
pub async fn template(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user).await?;
    let teams: Vec<(String, String)> = if scope.admin {
        sqlx::query_as("SELECT name, code FROM intern_teams WHERE is_active = 1 ORDER BY name, id")
            .fetch_all(&st.core.pool)
            .await?
    } else {
        sqlx::query_as("SELECT name, code FROM intern_teams WHERE is_active = 1 AND id = ? ORDER BY name, id")
            .bind(scope.team.as_deref().unwrap_or(""))
            .fetch_all(&st.core.pool)
            .await?
    };
    let mut team_rows = vec![vec![json!("name"), json!("code")]];
    team_rows.extend(teams.into_iter().map(|(n, c)| vec![json!(n), json!(c)]));
    let headers = ["muid", "team", "lead", "join_date", "end_date"].map(Value::from).to_vec();
    sheet::download(
        FILE_NAME,
        &[Sheet { name: "Interns", rows: vec![headers] }, Sheet { name: "Teams", rows: team_rows }],
    )
}

/// `LEAD_VALUES`.
///
/// ```
/// use interns::manage::interns::import::lead_value;
/// assert_eq!(lead_value("Yes"), Some(true));
/// assert_eq!(lead_value(""), Some(false));
/// assert_eq!(lead_value("0"), Some(false));
/// assert_eq!(lead_value("maybe"), None);
/// ```
pub fn lead_value(text: &str) -> Option<bool> {
    match text.to_lowercase().as_str() {
        "yes" | "y" | "true" | "1" => Some(true),
        "no" | "n" | "false" | "0" | "" => Some(false),
        _ => None,
    }
}

/// The columns the header row names (first place of each, lowercased).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns {
    muid: usize,
    team: usize,
    lead: Option<usize>,
    join: Option<usize>,
    end: Option<usize>,
}

/// The header row's columns, or the refusal naming what is missing.
///
/// ```
/// use interns::manage::interns::import::columns;
/// use serde_json::json;
/// assert!(columns(&[json!(" MUID "), json!("team")]).is_ok());
/// assert_eq!(columns(&[json!("lead")]).unwrap_err(),
///     "Missing required column(s): muid, team. Expected headers: muid, team, lead (optional), join_date, end_date.");
/// ```
///
/// # Errors
/// Django's text.
pub fn columns(header: &[Value]) -> Result<Columns, String> {
    let names: Vec<String> = header.iter().map(|h| sheet::text(h).to_lowercase()).collect();
    let at = |name: &str| names.iter().position(|n| n == name);
    let missing: Vec<&str> = ["muid", "team"].into_iter().filter(|h| at(h).is_none()).collect();
    match (at("muid"), at("team")) {
        (Some(muid), Some(team)) => {
            Ok(Columns { muid, team, lead: at("lead"), join: at("join_date"), end: at("end_date") })
        }
        _ => Err(format!(
            "Missing required column(s): {}. Expected headers: muid, team, lead (optional), join_date, end_date.",
            missing.join(", ")
        )),
    }
}

fn get(row: &[Value], at: Option<usize>) -> &Value {
    at.and_then(|i| row.get(i)).unwrap_or(&Value::Null)
}

/// The answer's tallies.
#[derive(Debug, Default)]
struct Tally {
    success: usize,
    promoted: usize,
    failed: Vec<Value>,
}

impl Tally {
    fn fail(&mut self, row: u32, muid: &str, reason: impl Into<String>) {
        let muid = if muid.is_empty() { "(empty)" } else { muid };
        self.failed.push(json!({"row": row, "muid": muid, "reason": reason.into()}));
    }
}

/// `POST interns/import/` with the workbook under `excel_file`.
pub async fn import(
    State(st): State<InternsState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    const UNREADABLE: &str = "Could not read the uploaded file. Please ensure it is a valid .xlsx file.";
    let scope = Scope::of(&st, &user).await?;
    if !scope.admin && scope.team.is_none() {
        return Err(ApiError::bad("You aren't in a team, so you can't import interns."));
    }
    let file = sheet::upload(form, FIELD).await.map_err(|e| ApiError::bad(e.message(UNREADABLE)))?;
    let file =
        file.ok_or_else(|| ApiError::bad("No file uploaded. Please attach an Excel file with key 'excel_file'."))?;
    if std::path::Path::new(&file.name).extension().is_none_or(|e| e != "xlsx") {
        return Err(ApiError::bad("Invalid file type. Only .xlsx files are supported."));
    }
    let rows = sheet::rows(&file.bytes).map_err(|e| ApiError::bad(e.message(UNREADABLE)))?;
    let (header, data): (&[Value], &[Row]) = match rows.split_first() {
        Some(((1, header), rest)) => (header, rest),
        _ => (&[], &rows),
    };
    let cols = columns(header).map_err(ApiError::bad)?;
    let (teams, people) = lookups(&st, data, cols).await?;
    let mut tally = Tally::default();
    let mut changed = Changed::default();
    let mut seen = HashSet::new();
    for (num, row) in data {
        let (muid, code) = (sheet::text(get(row, Some(cols.muid))), sheet::text(get(row, Some(cols.team))));
        let lead_raw = sheet::text(get(row, cols.lead));
        if muid.is_empty() && code.is_empty() && lead_raw.is_empty() {
            continue;
        }
        if muid.is_empty() || code.is_empty() {
            tally.fail(*num, &muid, "Both 'muid' and 'team' values are required.");
            continue;
        }
        let person = people.get(&muid.to_lowercase());
        if !seen.insert(person.cloned().unwrap_or_else(|| format!("muid:{}", muid.to_lowercase()))) {
            tally.fail(*num, &muid, "Duplicate muid in file — already processed earlier in this upload.");
            continue;
        }
        let Some(make_lead) = lead_value(&lead_raw) else {
            tally.fail(*num, &muid, format!("'lead' must be yes or no, not '{lead_raw}'."));
            continue;
        };
        if make_lead && !scope.admin {
            tally.fail(*num, &muid, "Only an admin can make a Lead.");
            continue;
        }
        let Some(team) = teams.get(&code.to_uppercase()) else {
            tally.fail(*num, &muid, format!("No team with code '{code}'."));
            continue;
        };
        if !scope.covers(team) {
            tally.fail(*num, &muid, "You can only onboard interns into your own team.");
            continue;
        }
        let (join, end) = (sheet::date(get(row, cols.join)), sheet::date(get(row, cols.end)));
        if matches!(join, Some(Err(()))) || matches!(end, Some(Err(()))) {
            tally.fail(*num, &muid, "join_date and end_date must be dates (YYYY-MM-DD).");
            continue;
        }
        let Some(person) = person else {
            tally.fail(*num, &muid, "No user found with this muid.");
            continue;
        };
        let dates = (join.and_then(Result::ok), end.and_then(Result::ok));
        match one_row(&st, &scope, person, team, make_lead, dates).await {
            Ok((outcome, c)) => {
                tally.success += 1;
                tally.promoted += usize::from(outcome == Outcome::Promoted);
                changed.merge(c);
            }
            Err(Error::Refused(text)) => tally.fail(*num, &muid, text),
            Err(Error::Db(_)) => tally.fail(*num, &muid, "Unexpected error."),
        }
    }
    changed.sync(&st.core).await;
    let response = json!({
        "success_count": tally.success,
        "promoted_count": tally.promoted,
        "failed_count": tally.failed.len(),
        "failed_rows": tally.failed,
    });
    Ok(ok_with(&Message::general("Bulk intern import completed."), &response))
}

/// One row in its own transaction.
async fn one_row(
    st: &InternsState,
    scope: &Scope,
    person: &str,
    team: &str,
    make_lead: bool,
    dates: (Option<chrono::NaiveDate>, Option<chrono::NaiveDate>),
) -> Result<(Outcome, Changed), Error> {
    let by = scope.by(st.now());
    let mut tx = st.core.pool.begin().await?;
    let done = membership::import(&mut tx, &by, person, team, make_lead, dates).await?;
    tx.commit().await?;
    Ok(done)
}

/// The active teams by upper-case code, and the active people the rows
/// name by lower-case μID: one query each.
async fn lookups(
    st: &InternsState,
    data: &[Row],
    cols: Columns,
) -> sqlx::Result<(HashMap<String, String>, HashMap<String, String>)> {
    let teams: Vec<(String, String)> =
        sqlx::query_as("SELECT id, code FROM intern_teams WHERE is_active = 1 ORDER BY id")
            .fetch_all(&st.core.pool)
            .await?;
    let teams = teams.into_iter().map(|(id, code)| (code.to_uppercase(), id)).collect();
    let muids: Vec<String> = (data.iter())
        .map(|(_, row)| sheet::text(get(row, Some(cols.muid))))
        .filter(|m| !m.is_empty())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut people = HashMap::new();
    if !muids.is_empty() {
        let sql = concat!("SELECT u.id, u.muid FROM `user` u WHERE u.muid IN ({ids}) AND ", platform::active_user!());
        let found: Vec<(String, String)> = fetch_in(&st.core.pool, sql, &[], &muids).await?;
        people.extend(found.into_iter().map(|(id, muid)| (muid.to_lowercase(), id)));
    }
    Ok((teams, people))
}
