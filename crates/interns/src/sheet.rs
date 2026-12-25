//! Uploaded import workbooks, as the intern import (`manage-interns/
//! interns/import/`) and the role import (`roles/bulk-assign-excel/`) read
//! them: the first sheet's rows, cell by cell, through
//! [`platform::sheet::first_sheet_cells`].
//!
//! Django read whole files with no limit (W4-INT-8). Here a file holds at
//! most [`MAX_BYTES`], unpacks to at most [`MAX_UNPACKED`] (counted while it
//! is unpacked), and its sheet at most [`MAX_CELLS`] cells and [`MAX_ROWS`]
//! rows with data (F-Q13). Rows keep their sheet number (row 1 holds the
//! headers).

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use axum::extract::Multipart;
use axum::extract::multipart::MultipartRejection;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::NaiveDate;
use platform::envelope::ApiError;
use platform::sheet::{CellsError, Sheet, XLSX, workbook};
use serde_json::Value;

/// The most bytes one uploaded file may hold.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// A route's body limit: the file and the multipart framing around it.
pub const BODY_LIMIT: usize = MAX_BYTES + 64 * 1024;
/// The most bytes a workbook may unpack to.
pub const MAX_UNPACKED: u64 = 20 * 1024 * 1024;
/// The most cells one sheet may hold.
pub const MAX_CELLS: usize = 50_000;
/// The most rows with data one file may hold (F-Q13).
pub const MAX_ROWS: usize = 500;

/// Why a file is refused before any row is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetError {
    /// More than [`MAX_BYTES`].
    TooBig,
    /// Not a readable workbook.
    Unreadable,
    /// It unpacks to more than [`MAX_UNPACKED`].
    Unpacked,
    /// More than [`MAX_CELLS`] cells.
    Cells,
    /// More than [`MAX_ROWS`] rows with data.
    Rows,
}

impl SheetError {
    /// The refusal's text; `unreadable` is the route's own.
    ///
    /// ```
    /// use interns::sheet::SheetError;
    /// assert_eq!(SheetError::Rows.message("x"), "A file may hold at most 500 rows.");
    /// assert_eq!(SheetError::TooBig.message("x"), "A file may hold at most 2 MiB.");
    /// assert_eq!(SheetError::Unreadable.message("Bad file."), "Bad file.");
    /// ```
    pub fn message(self, unreadable: &str) -> String {
        match self {
            Self::TooBig => format!("A file may hold at most {} MiB.", MAX_BYTES / (1024 * 1024)),
            Self::Unreadable => unreadable.to_owned(),
            Self::Unpacked => format!("A workbook may unpack to at most {} MiB.", MAX_UNPACKED / (1024 * 1024)),
            Self::Cells => format!("A file may hold at most {MAX_CELLS} cells."),
            Self::Rows => format!("A file may hold at most {MAX_ROWS} rows."),
        }
    }
}

/// A sheet row: its 1-based number and its cells by column (blank cells
/// `null`).
pub type Row = (u32, Vec<Value>);

/// The rows of the first sheet that hold a cell, in order; the header row
/// is the first when row 1 has one.
///
/// # Errors
/// [`SheetError`].
pub fn rows(bytes: &[u8]) -> Result<Vec<Row>, SheetError> {
    if bytes.len() > MAX_BYTES {
        return Err(SheetError::TooBig);
    }
    unpacked_within(bytes, MAX_UNPACKED)?;
    let mut grid: BTreeMap<u32, BTreeMap<u32, Value>> = BTreeMap::new();
    let mut data = 0;
    platform::sheet::first_sheet_cells(bytes, MAX_CELLS, |row, col, value| {
        if value.is_null() {
            return Ok(());
        }
        if row > 0 && !grid.contains_key(&row) {
            data += 1;
        }
        grid.entry(row).or_default().insert(col, value);
        if data > MAX_ROWS { Err(SheetError::Rows) } else { Ok(()) }
    })
    .map_err(|e| match e {
        CellsError::Unreadable => SheetError::Unreadable,
        CellsError::TooMany => SheetError::Cells,
        CellsError::Refused(e) => e,
    })?;
    Ok(grid
        .into_iter()
        .map(|(row, cells)| {
            let width = cells.keys().next_back().map_or(0, |c| *c as usize + 1);
            let mut line = vec![Value::Null; width];
            for (col, v) in cells {
                line[col as usize] = v;
            }
            (row + 1, line)
        })
        .collect())
}

/// Unpacks every file of the archive, counting the bytes, and refuses
/// past `max`.
fn unpacked_within(bytes: &[u8], max: u64) -> Result<(), SheetError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| SheetError::Unreadable)?;
    let mut left = max;
    for i in 0..archive.len() {
        let file = archive.by_index(i).map_err(|_| SheetError::Unreadable)?;
        let n = std::io::copy(&mut file.take(left + 1), &mut std::io::sink()).map_err(|_| SheetError::Unreadable)?;
        left = left.checked_sub(n).ok_or(SheetError::Unpacked)?;
    }
    Ok(())
}

/// `str(cell).strip()`, `""` for a blank cell.
///
/// ```
/// use interns::sheet::text;
/// use serde_json::json;
/// assert_eq!(text(&json!(null)), "");
/// assert_eq!(text(&json!(" ab ")), "ab");
/// assert_eq!(text(&json!(12)), "12");
/// assert_eq!(text(&json!(true)), "True");
/// ```
pub fn text(v: &Value) -> String {
    if v.is_null() { String::new() } else { platform::py::strip(&platform::py::to_str(v)).to_owned() }
}

/// Django's `parse_date` of a cell: `None` for a blank one, else the date
/// or `Err(())`. A date cell (read as its Excel serial number) is its
/// date; text is read as `YYYY-MM-DD`, the first ten characters.
///
/// ```
/// use interns::sheet::date;
/// use serde_json::json;
/// let d = |y, m, n| Some(Ok(chrono::NaiveDate::from_ymd_opt(y, m, n).unwrap()));
/// assert_eq!(date(&json!(null)), None);
/// assert_eq!(date(&json!("")), None);
/// assert_eq!(date(&json!(" 2026-03-01 00:00:00")), d(2026, 3, 1));
/// assert_eq!(date(&json!("46082")), d(2026, 3, 1));
/// assert_eq!(date(&json!("2026-3-1")), Some(Err(())));
/// assert_eq!(date(&json!(46082)), Some(Err(())));
/// ```
pub fn date(v: &Value) -> Option<Result<NaiveDate, ()>> {
    match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(serial(s).or_else(|| iso(platform::py::strip(s))).ok_or(())),
        _ => Some(Err(())),
    }
}

/// An Excel serial day number (the 1900 system, past its leap-day bug).
fn serial(s: &str) -> Option<NaiveDate> {
    let n: f64 = s.parse().ok().filter(|n: &f64| n.is_finite() && *n >= 61.0 && *n < 2_958_466.0)?;
    #[allow(clippy::cast_possible_truncation)]
    let days = n.floor() as i64;
    NaiveDate::from_ymd_opt(1899, 12, 30)?.checked_add_signed(chrono::Duration::days(days))
}

/// `date.fromisoformat(text[:10])`: exactly `YYYY-MM-DD`.
fn iso(text: &str) -> Option<NaiveDate> {
    let head: String = text.chars().take(10).collect();
    let b = head.as_bytes();
    let shaped = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !shaped {
        return None;
    }
    NaiveDate::parse_from_str(&head, "%Y-%m-%d").ok()
}

/// A file part: its name and bytes.
#[derive(Debug, Clone)]
pub struct File {
    /// The name the client gave.
    pub name: String,
    /// The bytes.
    pub bytes: Bytes,
}

/// The last file sent in `field` (DRF `request.FILES.get`). `None` when
/// there is none; a body past the route's limit is [`SheetError::TooBig`].
///
/// # Errors
/// [`SheetError::TooBig`].
pub async fn upload(form: Result<Multipart, MultipartRejection>, field: &str) -> Result<Option<File>, SheetError> {
    let too_big = |status: StatusCode| status == StatusCode::PAYLOAD_TOO_LARGE;
    let Ok(mut form) = form else { return Ok(None) };
    let mut file = None;
    loop {
        match form.next_field().await {
            Ok(Some(part)) => {
                let name = part.file_name().map(str::to_owned);
                if part.name() == Some(field)
                    && let Some(name) = name
                {
                    match part.bytes().await {
                        Ok(bytes) => file = Some(File { name, bytes }),
                        Err(e) if too_big(e.status()) => return Err(SheetError::TooBig),
                        Err(_) => return Ok(None),
                    }
                }
            }
            Ok(None) => break,
            Err(e) if too_big(e.status()) => return Err(SheetError::TooBig),
            Err(_) => return Ok(None),
        }
    }
    match file {
        Some(f) if f.bytes.len() > MAX_BYTES => Err(SheetError::TooBig),
        other => Ok(other),
    }
}

/// An `.xlsx` download of `sheets` named `file_name`.
///
/// # Errors
/// A failed write of the workbook (500).
pub fn download(file_name: &str, sheets: &[Sheet<'_>]) -> Result<Response, ApiError> {
    let bytes = workbook(sheets).map_err(ApiError::internal)?;
    let disposition = format!("attachment; filename=\"{file_name}\"");
    Ok(([(header::CONTENT_TYPE, XLSX.to_owned()), (header::CONTENT_DISPOSITION, disposition)], bytes).into_response())
}
