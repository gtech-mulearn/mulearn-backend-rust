//! `POST import/` (`ImportVoucherLogAPI`): vouchers from an `.xlsx`
//! workbook in the multipart field `voucher_log`.
//!
//! The first sheet is read under the seven [`HEADERS`] (W5-KV-6) within
//! [`SPEC`]'s caps, at most [`MAX_FILE`] bytes and [`MAX_ROWS`] rows with
//! data; a file that is no workbook is 400 "Invalid file." (W5-KV-7). Rows
//! are checked one by one ([`check`]) against one users query and one tasks
//! query (W5-KV-9). Every valid row is then issued in one transaction under
//! the code lock with one audit row each, a row repeating this year's
//! voucher failing alone (W5-KV-5); the mails are queued after the commit
//! (W5-KV-4). The answer is 200 `{Success, Failed}` whenever the file is
//! readable, failed rows in file order.

pub mod check;

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::openapi::{BadRequest, Envelope, Forbidden, ServerError};
use platform::permission::Permission;
use platform::sheet_rows::{self, Row, RowsError, Spec};
use platform::sql::{IDS, fetch_in};
use platform::time::{now_micros, whole_second};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::VouchersState;
use crate::form::DUPLICATE;
use crate::mail::{self, Kind};
use crate::openapi::{ImportForm, ImportResult};
use crate::store::{self, Outcome};
use check::{Holder, Known, TaskRef};

/// The import's columns, in the template's order.
pub const HEADERS: [&str; 7] = ["muid", "karma", "hashtag", "month", "week", "description", "event"];
/// The file field.
pub const FIELD: &str = "voucher_log";
/// The most bytes one file may hold.
pub const MAX_FILE: usize = 5 * 1024 * 1024;
/// The route's body limit: the file and the multipart framing around it.
pub const BODY_LIMIT: usize = MAX_FILE + 64 * 1024;
/// The most rows with data.
pub const MAX_ROWS: usize = 1000;
/// What the reader keeps to.
pub const SPEC: Spec = Spec { headers: &HEADERS, unpacked: 20 * 1024 * 1024, cells: 50_000, rows: MAX_ROWS };
/// No file (Django's text).
pub const NO_FILE: &str = "File not found.";

/// The refusal of a whole file.
///
/// ```
/// use platform::sheet_rows::RowsError;
/// use vouchers::import::refusal;
/// assert_eq!(refusal(RowsError::Unreadable), "Invalid file.");
/// assert_eq!(refusal(RowsError::Empty), "Empty csv file.");
/// assert_eq!(refusal(RowsError::Missing("week")), "week does not exist in the file.");
/// assert_eq!(refusal(RowsError::Rows), "File has too many rows (max 1000).");
/// ```
#[must_use]
pub fn refusal(e: RowsError) -> String {
    match e {
        RowsError::Unreadable => "Invalid file.".to_owned(),
        RowsError::Unpacked => format!("A workbook may unpack to at most {} MiB.", SPEC.unpacked / (1024 * 1024)),
        RowsError::Cells => format!("A file may hold at most {} cells.", SPEC.cells),
        RowsError::Rows => format!("File has too many rows (max {MAX_ROWS})."),
        RowsError::Empty => "Empty csv file.".to_owned(),
        RowsError::Missing(key) => format!("{key} does not exist in the file."),
    }
}

/// A file over [`MAX_FILE`].
fn too_big() -> ApiError {
    ApiError::bad(format!("A file may hold at most {} MiB.", MAX_FILE / (1024 * 1024)))
}

/// The last file sent in [`FIELD`].
async fn upload(form: Result<Multipart, MultipartRejection>) -> ApiResult<Bytes> {
    let refused =
        |status: StatusCode| if status == StatusCode::PAYLOAD_TOO_LARGE { too_big() } else { ApiError::bad(NO_FILE) };
    let mut form = form.map_err(|e| refused(e.status()))?;
    let mut file = None;
    while let Some(part) = form.next_field().await.map_err(|e| refused(e.status()))? {
        if part.name() == Some(FIELD) && part.file_name().is_some() {
            file = Some(part.bytes().await.map_err(|e| refused(e.status()))?);
        }
    }
    let file = file.ok_or_else(|| ApiError::bad(NO_FILE))?;
    if file.len() > MAX_FILE {
        return Err(too_big());
    }
    Ok(file)
}

/// The truthy texts `key` holds across `rows`.
fn named(rows: &[Row], key: &str) -> Vec<String> {
    let mut names: Vec<String> =
        rows.iter().filter_map(|r| r.get(key)).filter(|v| platform::py::truthy(v)).map(platform::py::to_str).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The accounts and tasks `rows` name: one query each.
async fn known(conn: &mut MySqlConnection, rows: &[Row]) -> sqlx::Result<Known> {
    let users: Vec<Holder> = fetch_in(
        &mut *conn,
        &format!("SELECT u.id, u.muid, u.full_name FROM `user` u WHERE {} AND u.muid IN ({IDS})", platform::db::ACTIVE),
        &[],
        &named(rows, "muid"),
    )
    .await?;
    let tasks: Vec<TaskRef> = fetch_in(
        &mut *conn,
        "SELECT id, hashtag FROM task_list WHERE is_deleted = 0 AND hashtag IN ({ids})",
        &[],
        &named(rows, "hashtag"),
    )
    .await?;
    Ok(Known::new(users, tasks))
}

/// `POST import/`: `{Success, Failed}`.
///
/// # Errors
/// 403 without `voucher.manage`; 400 for no file, a file too big, not a
/// workbook, empty, without a header or with too many rows.
#[utoipa::path(
    post,
    path = "/import/",
    operation_id = "vouchers.import",
    tag = "vouchers",
    summary = "Issue vouchers from a workbook",
    description = "Reads the first sheet of the workbook, checks each row, and issues every valid row in one \
        transaction; a row that repeats this year's voucher fails alone. The mails are queued after the commit. \
        Any readable file answers 200, with the issued vouchers and the refused rows in file order.",
    request_body(content = ImportForm, content_type = "multipart/form-data"),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "What was issued and what was refused.", body = Envelope<ImportResult>),
        (status = 400, response = BadRequest),
        (status = 403, response = Forbidden),
        (status = "5XX", response = ServerError),
    )
)]
pub async fn import(
    State(st): State<VouchersState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::VoucherManage).await?;
    let file = upload(form).await?;
    let rows = tokio::task::spawn_blocking(move || sheet_rows::rows(&file, &SPEC))
        .await
        .map_err(ApiError::internal)?
        .map_err(|e| ApiError::bad(refusal(e)))?;
    let mut conn = st.core.pool.acquire().await?;
    let known = known(&mut conn, &rows).await?;
    drop(conn);
    let checked = check::classify(&rows, &known, user.id());
    let drafts: Vec<store::Draft> = checked.valid.iter().map(|v| v.draft.clone()).collect();
    let outcome = if drafts.is_empty() {
        Outcome::default()
    } else {
        store::issue(&st.core.pool, user.id(), Action::VoucherImport, &drafts, whole_second(now_micros())).await?
    };
    let mut failed = checked.failed;
    failed.extend(outcome.duplicates.iter().map(|&i| (checked.valid[i].at, DUPLICATE.to_owned())));
    failed.sort_by_key(|(at, _)| *at);
    let failed: Vec<Value> = failed.iter().map(|(at, error)| check::failed_row(&rows[*at], error)).collect();
    let success: Vec<Value> =
        outcome.issued.iter().map(|v| check::success_row(&checked.valid[v.at], &v.code)).collect();
    st.core
        .celery
        .hand_off_all(outcome.issued.iter().map(|v| mail::job(&v.id, Kind::Import)).collect(), "voucher mail");
    Ok(envelope::ok(&json!({"Success": success, "Failed": failed})))
}

#[cfg(test)]
mod tests;
