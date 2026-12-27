//! `GET base-template/` (Django's `OrganisationBaseTemplateAPI`), for
//! Admins (W3-ORG-18: Django let any signed-in user have it): the import
//! workbook, built in memory (W3-ORG-18: Django left a temporary file
//! behind on every call).
//!
//! Its content is Django's: sheet `Sheet1` with the five import headers,
//! and sheet `Data Definitions` with the headers `org_type`, `affiliation`
//! and `district` over the four types, every affiliation title and every
//! district name, each column from row 2, in id order. Its bytes are not
//! Django's (W4-ORG-2): the cells are inline strings, the headers bold, and
//! Django's column widths and other styles are not kept
//! ([`platform::sheet::workbook`]).

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::permission::Permission;
use platform::sheet::{Sheet, XLSX, workbook};
use serde_json::Value;

use super::sheet::HEADERS;
use crate::OrgsState;
use crate::kind::OrgType;

/// The download's file name (Django's).
pub const FILE_NAME: &str = "organisation_base_template.xlsx";

/// The two sheets of the template, from the types, affiliation titles and
/// district names: each list a column from row 2.
///
/// ```
/// use orgs::import::template::sheets;
/// let s = sheets(&["T".into()], &["D".into(), "E".into()]);
/// assert_eq!((s[0].name, s[1].name), ("Sheet1", "Data Definitions"));
/// assert_eq!(s[0].rows, vec![["title", "code", "org_type", "affiliation", "district"].map(serde_json::Value::from).to_vec()]);
/// assert_eq!(s[1].rows[1], ["College", "T", "D"].map(serde_json::Value::from).to_vec());
/// assert_eq!(s[1].rows[2], vec!["Company".into(), serde_json::Value::Null, "E".into()]);
/// assert_eq!(s[1].rows.len(), 5);
/// ```
pub fn sheets<'a>(affiliations: &[String], districts: &[String]) -> [Sheet<'a>; 2] {
    let types: Vec<String> = OrgType::ALL.iter().map(|t| t.as_str().to_owned()).collect();
    let columns = [&types[..], affiliations, districts];
    let height = columns.iter().map(|c| c.len()).max().unwrap_or(0);
    let mut defined = vec![["org_type", "affiliation", "district"].map(Value::from).to_vec()];
    for row in 0..height {
        defined.push(columns.iter().map(|c| c.get(row).map_or(Value::Null, |v| Value::from(v.as_str()))).collect());
    }
    [
        Sheet { name: "Sheet1", rows: vec![HEADERS.map(Value::from).to_vec()] },
        Sheet { name: "Data Definitions", rows: defined },
    ]
}

/// `GET base-template/`.
pub async fn base_template(State(st): State<OrgsState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgImport).await?;
    let mut conn = st.core.pool.acquire().await?;
    let affiliations: Vec<(String,)> =
        sqlx::query_as("SELECT title FROM org_affiliation ORDER BY id").fetch_all(&mut *conn).await?;
    let districts: Vec<(String,)> =
        sqlx::query_as("SELECT name FROM district ORDER BY id").fetch_all(&mut *conn).await?;
    let affiliations: Vec<String> = affiliations.into_iter().map(|(t,)| t).collect();
    let districts: Vec<String> = districts.into_iter().map(|(n,)| n).collect();
    let bytes = workbook(&sheets(&affiliations, &districts)).map_err(ApiError::internal)?;
    let disposition = format!("attachment; filename=\"{FILE_NAME}\"");
    Ok(([(header::CONTENT_TYPE, XLSX.to_owned()), (header::CONTENT_DISPOSITION, disposition)], bytes).into_response())
}
