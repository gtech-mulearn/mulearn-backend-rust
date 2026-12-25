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
//! (W4-ORG-1). The reading is [`platform::sheet_rows`]'s.

use platform::sheet_rows::{self, RowsError, Spec};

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
pub use platform::sheet_rows::Row;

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
    let spec = Spec { headers: &HEADERS, unpacked: limits.unpacked, cells: limits.cells, rows: limits.rows };
    sheet_rows::rows(bytes, &spec).map_err(|e| match e {
        RowsError::Unreadable => SheetError::Unreadable,
        RowsError::Unpacked => SheetError::Unpacked,
        RowsError::Cells => SheetError::Cells,
        RowsError::Rows => SheetError::Rows,
        RowsError::Empty => SheetError::Empty,
        RowsError::Missing(key) => SheetError::Missing(key),
    })
}

#[cfg(test)]
#[path = "sheet_tests.rs"]
mod tests;
