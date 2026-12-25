//! `POST hiring/csv/` (`HiringCSVAPI.post`): new posts from the CSV file in
//! the multipart field `file`, UTF-8 with or without a byte order mark,
//! read as [`crate::csv`] reads it.
//!
//! The system columns of an export (`id`, `created_by`, `created_at`,
//! `updated_by`, `updated_at`) are ignored, so an export imports again; an
//! empty cell is null. Each row is checked as a create ([`crate::form`]).
//! A file holds at most [`MAX_FILE`] bytes and [`MAX_ROWS`] rows, and the
//! valid rows go in together, in one transaction, after every row was
//! checked (W4-CAR-3: Django had no limits and saved row by row, so a
//! timeout left half a file). The answer counts the posts made and lists
//! each refused row's number (the header is row 1) and errors.

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::Body;
use platform::permission::Permission;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use crate::CareerLabState;
use crate::csv::{Row, dict_rows};
use crate::form::{self, Cell, Columns};

/// The most bytes the file may hold.
pub const MAX_FILE: usize = 2 * 1024 * 1024;
/// The route's body limit: the file and the multipart framing around it.
pub const BODY_LIMIT: usize = MAX_FILE + 64 * 1024;
/// The most data rows the file may hold.
pub const MAX_ROWS: usize = 2000;
/// The multipart field (Django's).
pub const FIELD: &str = "file";
/// No file (Django's text).
pub const NO_FILE: &str = "No CSV file provided.";
/// Not UTF-8 (Django's text).
pub const UNDECODABLE: &str = "Unable to decode CSV file. Please upload a UTF-8 encoded CSV.";
/// The export's columns an import ignores.
pub const SYSTEM: [&str; 5] = ["id", "created_by", "created_at", "updated_by", "updated_at"];

/// A file over [`MAX_FILE`].
pub fn too_big() -> String {
    format!("A file may hold at most {} MiB.", MAX_FILE / (1024 * 1024))
}

/// A file over [`MAX_ROWS`].
pub fn too_many() -> String {
    format!("A file may hold at most {MAX_ROWS} rows.")
}

/// The last file sent in [`FIELD`], or the refusal: none, or a body past
/// the limit.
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

/// The file's text: `utf-8-sig`.
///
/// ```
/// use career_lab::import::decode;
/// assert_eq!(decode(b"\xEF\xBB\xBFrole\n"), Some("role\n"));
/// assert_eq!(decode(b"role"), Some("role"));
/// assert_eq!(decode(b"\xFF"), None);
/// ```
pub fn decode(bytes: &[u8]) -> Option<&str> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    std::str::from_utf8(bytes).ok()
}

/// A row as the serializer receives it: the system columns dropped, an
/// empty or missing cell null.
pub fn body(row: &Row) -> Body {
    let mut data = Map::new();
    for (column, cell) in &row.cells {
        if SYSTEM.contains(&column.as_str()) {
            continue;
        }
        let value = cell.as_deref().filter(|c| !c.is_empty()).map_or(Value::Null, Value::from);
        data.insert(column.clone(), value);
    }
    Body::from_json(data)
}

/// The rows that pass, and the errors of the others as `{row, errors}`.
pub fn sort(rows: &[Row]) -> (Vec<Columns>, Vec<Value>) {
    let mut valid = Vec::new();
    let mut errors = Vec::new();
    for row in rows {
        match form::check(&body(row), true) {
            Ok(cells) => valid.push(cells),
            Err(e) => errors.push(json!({"row": row.number, "errors": e.0})),
        }
    }
    (valid, errors)
}

/// The writable columns, in field order.
pub const FIELDS: [&str; 12] = [
    "posted_date",
    "role",
    "organization",
    "title",
    "location",
    "lastdate",
    "applylink",
    "jdlink",
    "duration",
    "remuneration",
    "vacancies",
    "extracontent",
];

/// Rows per `INSERT`.
const CHUNK: usize = 500;

/// `cells` over every [`FIELDS`] column, null where a column was not given.
pub fn full(cells: &Columns) -> Vec<&Cell> {
    const NULL: &Cell = &Cell::Text(None);
    FIELDS.iter().map(|f| cells.iter().find(|(c, _)| c == f).map_or(NULL, |(_, v)| v)).collect()
}

/// Inserts `rows` as new posts by `by`, [`CHUNK`] rows a statement.
async fn insert_all(conn: &mut MySqlConnection, rows: &[Columns], by: &str) -> sqlx::Result<()> {
    let now = platform::time::now_micros();
    for chunk in rows.chunks(CHUNK) {
        let sql = format!(
            "INSERT INTO hiring (id, {}, created_by_id, updated_by_id, created_at, updated_at) VALUES {}",
            FIELDS.join(", "),
            platform::sql::rows(chunk.len(), FIELDS.len() + 5)
        );
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
        for cells in chunk {
            q = q.bind(uuid::Uuid::new_v4().to_string());
            for cell in full(cells) {
                q = match cell {
                    Cell::Text(v) => q.bind(v.clone()),
                    Cell::Date(v) => q.bind(*v),
                    Cell::Int(v) => q.bind(*v),
                };
            }
            q = q.bind(by.to_owned()).bind(by.to_owned()).bind(now).bind(now);
        }
        q.execute(&mut *conn).await?;
    }
    Ok(())
}

/// `POST hiring/csv/`.
pub async fn import(
    State(st): State<CareerLabState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CareerLabManage).await?;
    let file = upload(form).await?;
    let text = decode(&file).ok_or_else(|| ApiError::bad(UNDECODABLE))?;
    let (_, rows) = dict_rows(text);
    if rows.len() > MAX_ROWS {
        return Err(ApiError::bad(too_many()));
    }
    let (valid, errors) = sort(&rows);
    let mut tx = st.core.pool.begin().await?;
    insert_all(&mut tx, &valid, user.id()).await?;
    tx.commit().await?;
    let created = valid.len();
    Ok(ok_with(
        &Message::general(format!("Imported {created} hiring posting(s).")),
        &json!({"created": created, "errors": errors}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_drop_system_columns_and_empty_cells() {
        let (_, rows) = dict_rows("id,role,organization,lastdate,created_by\nx,Dev,,2027-01-02,Asha\n");
        let b = body(&rows[0]);
        assert!(b.get("id").is_none() && b.get("created_by").is_none());
        assert_eq!(b.get("organization"), Some(&Value::Null));
        assert_eq!(b.get("role"), Some(&Value::from("Dev")));
    }

    #[test]
    fn rows_are_sorted_into_valid_ones_and_numbered_errors() {
        let text = "role,organization,lastdate,vacancies\nDev,Org,2027-01-02,2\n\nOps,,2027-01-02,x\n";
        let (_, rows) = dict_rows(text);
        let (valid, errors) = sort(&rows);
        assert_eq!(valid.len(), 1);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0]["row"], 3);
        assert_eq!(errors[0]["errors"]["organization"][0], "This field may not be null.");
        assert_eq!(errors[0]["errors"]["vacancies"][0], "A valid integer is required.");
    }

    #[test]
    fn missing_columns_are_null() {
        let cells: Columns = vec![("role", Cell::Text(Some("Dev".into()))), ("vacancies", Cell::Int(Some(2)))];
        let all = full(&cells);
        assert_eq!(all.len(), FIELDS.len());
        assert_eq!(all[1], &Cell::Text(Some("Dev".into())));
        assert_eq!(all[10], &Cell::Int(Some(2)));
        assert_eq!(all[0], &Cell::Text(None));
    }

    #[test]
    fn limits_are_told_in_their_units() {
        assert_eq!(too_big(), "A file may hold at most 2 MiB.");
        assert_eq!(too_many(), "A file may hold at most 2000 rows.");
        assert_eq!(BODY_LIMIT, MAX_FILE + 65_536);
    }

    #[test]
    fn a_leading_bom_is_dropped_and_other_bytes_kept() {
        assert_eq!(decode(b"\xEF\xBB\xBFrole,x"), Some("role,x"));
        assert_eq!(decode(b"role\xEF\xBB\xBF"), Some("role\u{feff}"));
        assert_eq!(decode(&[0xff, 0xfe, 0x41]), None);
    }
}
