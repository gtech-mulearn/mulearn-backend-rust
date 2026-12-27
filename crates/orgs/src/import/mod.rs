//! `POST import/` (Django's `OrganisationImportAPI`), for Admins, and its
//! workbook ([`template`]).
//!
//! The multipart field `organisation_list` holds an `.xlsx` workbook of at
//! most [`MAX_FILE`] bytes (W3-ORG-25), read by [`sheet`] within its limits
//! and checked row by row by [`check`]. Every valid row is created in one
//! transaction by the create's own code (`institute::write::insert`): each
//! College gets its `college` row, each row an audit row, and after the
//! commit Discord hears of each new community (W3-ORG-10, W3-ORG-19). The
//! answer is Django's, always 200: `{Success: [...], Failed: [...]}`.
//!
//! A code another write takes while the file is checked refuses the whole
//! file with the create's message; nothing is written.

pub mod check;
pub mod sheet;
pub mod template;

use axum::Router;
use axum::extract::multipart::MultipartRejection;
use axum::extract::{DefaultBodyLimit, Multipart, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Errors;
use platform::permission::Permission;
use platform::search::fold;
use platform::sql::{IDS, fetch_in};
use serde_json::json;
use sqlx::MySqlConnection;

use self::check::{Known, found};
use crate::institute::write;
use crate::{ORGANISATION, OrgsState};

/// The most bytes one uploaded file may hold.
pub const MAX_FILE: usize = 5 * 1024 * 1024;
/// The route's body limit: the file and the multipart framing around it.
pub const BODY_LIMIT: usize = MAX_FILE + 64 * 1024;
/// The multipart field (Django's).
pub const FIELD: &str = "organisation_list";
/// No file in the field (Django's text).
pub const NO_FILE: &str = "File not found.";

/// A file over [`MAX_FILE`].
pub fn too_big() -> String {
    format!("A file may hold at most {} MiB.", MAX_FILE / (1024 * 1024))
}

/// The import and template routes.
pub fn router() -> Router<OrgsState> {
    Router::new()
        .route(&format!("{ORGANISATION}/import/"), post(import).layer(DefaultBodyLimit::max(BODY_LIMIT)))
        .route(&format!("{ORGANISATION}/base-template/"), get(template::base_template))
}

/// The last file sent in [`FIELD`] (DRF's `request.FILES[...]`), or the
/// refusal: none, or a body past the limit.
async fn upload(form: Result<Multipart, MultipartRejection>) -> ApiResult<Bytes> {
    let refused = |status: StatusCode| {
        if status == StatusCode::PAYLOAD_TOO_LARGE { ApiError::bad(too_big()) } else { ApiError::bad(NO_FILE) }
    };
    let mut form = form.map_err(|e| refused(e.status()))?;
    let mut file = None;
    while let Some(field) = form.next_field().await.map_err(|e| refused(e.status()))? {
        if field.name() == Some(FIELD) && field.file_name().is_some() {
            file = Some(field.bytes().await.map_err(|e| refused(e.status()))?);
        }
    }
    let file = file.ok_or_else(|| ApiError::bad(NO_FILE))?;
    if file.len() > MAX_FILE {
        return Err(ApiError::bad(too_big()));
    }
    Ok(file)
}

/// What the database holds for the file's names, the affiliations and
/// districts read `FOR SHARE` so neither can go before the commit.
async fn known(conn: &mut MySqlConnection, rows: &[sheet::Row]) -> sqlx::Result<Known> {
    let (titles, codes) = check::names(rows);
    let titles: Vec<(String,)> =
        fetch_in(&mut *conn, &format!("SELECT title FROM organization WHERE title IN ({IDS})"), &[], &titles).await?;
    let codes: Vec<(String,)> =
        fetch_in(&mut *conn, &format!("SELECT code FROM organization WHERE code IN ({IDS})"), &[], &codes).await?;
    Ok(Known {
        titles: titles.into_iter().map(|(t,)| fold(&t)).collect(),
        codes: codes.into_iter().map(|(c,)| fold(&c)).collect(),
        ..Known::default()
    })
}

/// The affiliations and districts the rows name, into `known`.
async fn places(conn: &mut MySqlConnection, named: &[check::Named], known: &mut Known) -> sqlx::Result<()> {
    let (affiliations, districts) = check::places(named);
    let sql = format!("SELECT id, title FROM org_affiliation WHERE title IN ({IDS}) FOR SHARE");
    known.affiliations = found(fetch_in(&mut *conn, &sql, &[], &affiliations).await?);
    let sql = format!("SELECT id, name FROM district WHERE name IN ({IDS}) FOR SHARE");
    known.districts = found(fetch_in(&mut *conn, &sql, &[], &districts).await?);
    Ok(())
}

/// `POST import/` with the multipart file `organisation_list`.
pub async fn import(
    State(st): State<OrgsState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgImport).await?;
    let file = upload(form).await?;
    let read = tokio::task::spawn_blocking(move || sheet::rows(&file)).await.map_err(ApiError::internal)?;
    let rows = read.map_err(|e| ApiError::bad(e.message()))?;
    let mut tx = st.core.pool.begin().await?;
    let mut known = known(&mut tx, &rows).await?;
    let (named, failed) = check::step_one(rows, &known);
    places(&mut tx, &named, &mut known).await?;
    let checked = check::step_two_all(named, &known, failed);
    write::insert(&mut tx, &checked.inputs, user.id(), Action::OrgImport)
        .await
        .map_err(|e| write::unique(e, Errors::into_general_error))?;
    tx.commit().await?;
    write::announce(&st, &checked.inputs);
    Ok(envelope::ok(&json!({"Success": checked.success, "Failed": checked.failed})))
}
