//! Reading an import workbook (Django's `ImportCSV.read_excel_file`): the
//! first sheet's rows under the headers of row 1, each a map of every named
//! column to its cell, as openpyxl reads cells ([`platform::sheet::cell`]:
//! whole numbers are integers, blank cells `null`). Rows with no truthy cell are dropped, as Django drops
//! them.
//!
//! Every limit is checked before the rows are used (W3-ORG-25): the
//! workbook unpacks to at most [`MAX_UNPACKED`] bytes (counted while it is
//! unpacked, never trusting the sizes it declares), the sheet is read one
//! cell at a time up to [`MAX_CELLS`] cells, and at most [`MAX_ROWS`] rows
//! may hold data. Django read the active sheet; this reads the first
//! (W4-ORG-1).

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use platform::py;
use platform::sheet::{self as book, CellsError};
use serde_json::{Map, Value};

/// The most rows with data one file may hold.
pub const MAX_ROWS: usize = 5000;
/// The most cells one sheet may hold, counted as they are read: room for
/// [`MAX_ROWS`] rows of a sheet with many more columns than the template's.
pub const MAX_CELLS: usize = 200_000;
/// The most bytes a workbook may unpack to.
pub const MAX_UNPACKED: u64 = 50 * 1024 * 1024;
/// The headers row 1 must hold, in the order Django checks them.
pub const HEADERS: [&str; 5] = ["title", "code", "org_type", "affiliation", "district"];

/// One data row: every named column's cell, in column order.
pub type Row = Map<String, Value>;

/// Why a workbook is refused.
#[derive(Debug, PartialEq, Eq)]
pub enum SheetError {
    /// Not a readable `.xlsx` workbook.
    Unreadable,
    /// It unpacks to more than [`MAX_UNPACKED`] bytes.
    Unpacked,
    /// The sheet holds more than [`MAX_CELLS`] cells.
    Cells,
    /// More than [`MAX_ROWS`] rows hold data.
    Rows,
    /// The sheet holds no cell (Django's "Empty csv file.").
    Empty,
    /// Row 1 lacks this header.
    Missing(&'static str),
}

impl SheetError {
    /// The refusal's text: Django's for an empty sheet and a missing header.
    ///
    /// ```
    /// use orgs::import::sheet::SheetError;
    /// assert_eq!(SheetError::Missing("code").message(), "code does not exist in the file.");
    /// assert_eq!(SheetError::Empty.message(), "Empty csv file.");
    /// assert_eq!(SheetError::Rows.message(), "A file may hold at most 5000 rows.");
    /// ```
    pub fn message(&self) -> String {
        match self {
            Self::Unreadable => "The file is not a readable .xlsx workbook.".to_owned(),
            Self::Unpacked => format!("A workbook may unpack to at most {} MiB.", MAX_UNPACKED / (1024 * 1024)),
            Self::Cells => format!("A file may hold at most {MAX_CELLS} cells."),
            Self::Rows => format!("A file may hold at most {MAX_ROWS} rows."),
            Self::Empty => "Empty csv file.".to_owned(),
            Self::Missing(key) => format!("{key} does not exist in the file."),
        }
    }
}

/// The limits one read keeps to.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Bytes unpacked.
    pub unpacked: u64,
    /// Cells read.
    pub cells: usize,
    /// Rows with data.
    pub rows: usize,
}

impl Limits {
    /// [`MAX_UNPACKED`], [`MAX_CELLS`] and [`MAX_ROWS`].
    pub const DEFAULT: Self = Self { unpacked: MAX_UNPACKED, cells: MAX_CELLS, rows: MAX_ROWS };
}

/// The rows of `bytes` within [`Limits::DEFAULT`].
///
/// # Errors
/// [`SheetError`].
pub fn rows(bytes: &[u8]) -> Result<Vec<Row>, SheetError> {
    rows_within(bytes, Limits::DEFAULT)
}

/// The rows of `bytes` within `limits`.
///
/// # Errors
/// [`SheetError`].
pub fn rows_within(bytes: &[u8], limits: Limits) -> Result<Vec<Row>, SheetError> {
    unpacked_within(bytes, limits.unpacked)?;
    let mut sheet = Sheet { max_rows: limits.rows, ..Sheet::default() };
    let read = book::first_sheet_cells(bytes, limits.cells, |row, col, value| sheet.take(row, col, value)).map_err(
        |e| match e {
            CellsError::Unreadable => SheetError::Unreadable,
            CellsError::TooMany => SheetError::Cells,
            CellsError::Refused(e) => e,
        },
    )?;
    if read == 0 {
        return Err(SheetError::Empty);
    }
    sheet.finish()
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

/// A sheet's rows as its cells arrive, row by row.
#[derive(Debug, Default)]
struct Sheet {
    /// Row 1's cells.
    headers: Vec<(u32, Value)>,
    /// Each header name and the column it reads, once row 1 is done: a
    /// name's first place and its last column, as a Python dict keeps them.
    columns: Option<Vec<(String, u32)>>,
    /// The data row being read and its cells.
    row: Option<(u32, BTreeMap<u32, Value>)>,
    max_rows: usize,
    out: Vec<Row>,
}

impl Sheet {
    /// The header columns, checked once.
    fn columns(&mut self) -> Result<&[(String, u32)], SheetError> {
        if self.columns.is_none() {
            let mut columns: Vec<(String, u32)> = Vec::new();
            for (col, header) in self.headers.iter().filter(|(_, h)| !h.is_null()) {
                let name = py::to_str(header);
                match columns.iter_mut().find(|(n, _)| *n == name) {
                    Some(found) => found.1 = *col,
                    None => columns.push((name, *col)),
                }
            }
            if let Some(key) = HEADERS.iter().find(|k| !columns.iter().any(|(n, _)| n == *k)) {
                return Err(SheetError::Missing(key));
            }
            self.columns = Some(columns);
        }
        Ok(self.columns.as_deref().unwrap_or_default())
    }

    fn take(&mut self, row: u32, col: u32, value: Value) -> Result<(), SheetError> {
        if row == 0 {
            self.headers.push((col, value));
            return Ok(());
        }
        self.columns()?;
        if self.row.as_ref().map(|(r, _)| *r) != Some(row) {
            self.flush()?;
            self.row = Some((row, BTreeMap::new()));
        }
        if let Some((_, cells)) = self.row.as_mut() {
            cells.insert(col, value);
        }
        Ok(())
    }

    /// Ends the current data row, kept when a named cell is truthy.
    fn flush(&mut self) -> Result<(), SheetError> {
        let Some((_, cells)) = self.row.take() else { return Ok(()) };
        let columns = self.columns()?;
        let row: Row =
            columns.iter().map(|(name, col)| (name.clone(), cells.get(col).cloned().unwrap_or(Value::Null))).collect();
        if !row.values().any(py::truthy) {
            return Ok(());
        }
        if self.out.len() == self.max_rows {
            return Err(SheetError::Rows);
        }
        self.out.push(row);
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<Row>, SheetError> {
        self.columns()?;
        self.flush()?;
        Ok(self.out)
    }
}

#[cfg(test)]
#[path = "sheet_tests.rs"]
mod tests;
