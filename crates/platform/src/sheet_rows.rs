//! Import workbooks read as Django's `ImportCSV.read_excel_file` reads
//! them: the first sheet's rows under the headers of row 1, each a map of
//! every named column to its cell, as openpyxl reads cells
//! ([`crate::sheet::cell`]: whole numbers are integers, blank cells
//! `null`). Rows with no truthy cell are dropped, as Django's imports drop
//! them.
//!
//! Every limit of a [`Spec`] is checked before the rows are used: the
//! workbook unpacks to at most `unpacked` bytes (counted while it is
//! unpacked, never trusting the sizes it declares), the sheet is read one
//! cell at a time up to `cells` cells, and at most `rows` rows may hold
//! data. Django read the active sheet; this reads the first.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use serde_json::{Map, Value};

use crate::py;
use crate::sheet::{self as book, CellsError};

/// One data row: every named column's cell, in column order.
pub type Row = Map<String, Value>;

/// What one import reads: the headers row 1 must hold, in the order they
/// are checked, and the limits.
#[derive(Debug, Clone, Copy)]
pub struct Spec {
    /// The headers row 1 must hold.
    pub headers: &'static [&'static str],
    /// Bytes unpacked.
    pub unpacked: u64,
    /// Cells read.
    pub cells: usize,
    /// Rows with data.
    pub rows: usize,
}

/// Why a workbook is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowsError {
    /// Not a readable `.xlsx` workbook.
    Unreadable,
    /// It unpacks to more than the spec's bytes.
    Unpacked,
    /// The sheet holds more than the spec's cells.
    Cells,
    /// More than the spec's rows hold data.
    Rows,
    /// The sheet holds no cell (Django's "Empty csv file.").
    Empty,
    /// Row 1 lacks this header.
    Missing(&'static str),
}

/// The rows of `bytes` within `spec`.
///
/// ```
/// use platform::sheet::{Sheet, workbook};
/// use platform::sheet_rows::{RowsError, Spec, rows};
/// use serde_json::json;
/// let spec = Spec { headers: &["a"], unpacked: 1 << 20, cells: 100, rows: 1 };
/// let file = |r: Vec<Vec<serde_json::Value>>| workbook(&[Sheet { name: "S", rows: r }]).unwrap();
/// let read = rows(&file(vec![vec![json!("a"), json!("b")], vec![json!(1), json!(null)], vec![json!(""), json!(0)]]), &spec);
/// assert_eq!(read.unwrap()[0], json!({"a": 1, "b": null}).as_object().unwrap().clone());
/// assert_eq!(rows(&file(vec![vec![json!("b")], vec![json!(1)]]), &spec), Err(RowsError::Missing("a")));
/// assert_eq!(rows(&file(vec![vec![json!("a")], vec![json!(1)], vec![json!(2)]]), &spec), Err(RowsError::Rows));
/// ```
///
/// # Errors
/// [`RowsError`].
pub fn rows(bytes: &[u8], spec: &Spec) -> Result<Vec<Row>, RowsError> {
    unpacked_within(bytes, spec.unpacked)?;
    let mut sheet = Sheet { spec: *spec, headers: Vec::new(), columns: None, row: None, out: Vec::new() };
    let read = book::first_sheet_cells(bytes, spec.cells, |row, col, value| sheet.take(row, col, value)).map_err(
        |e| match e {
            CellsError::Unreadable => RowsError::Unreadable,
            CellsError::TooMany => RowsError::Cells,
            CellsError::Refused(e) => e,
        },
    )?;
    if read == 0 {
        return Err(RowsError::Empty);
    }
    sheet.finish()
}

/// Unpacks every file of the archive, counting the bytes, and refuses
/// past `max`.
fn unpacked_within(bytes: &[u8], max: u64) -> Result<(), RowsError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| RowsError::Unreadable)?;
    let mut left = max;
    for i in 0..archive.len() {
        let file = archive.by_index(i).map_err(|_| RowsError::Unreadable)?;
        let n = std::io::copy(&mut file.take(left + 1), &mut std::io::sink()).map_err(|_| RowsError::Unreadable)?;
        left = left.checked_sub(n).ok_or(RowsError::Unpacked)?;
    }
    Ok(())
}

/// A sheet's rows as its cells arrive, row by row.
#[derive(Debug)]
struct Sheet {
    spec: Spec,
    /// Row 1's cells.
    headers: Vec<(u32, Value)>,
    /// Each header name and the column it reads, once row 1 is done: a
    /// name's first place and its last column, as a Python dict keeps them.
    columns: Option<Vec<(String, u32)>>,
    /// The data row being read and its cells.
    row: Option<(u32, BTreeMap<u32, Value>)>,
    out: Vec<Row>,
}

impl Sheet {
    /// The header columns, checked once.
    fn columns(&mut self) -> Result<&[(String, u32)], RowsError> {
        if self.columns.is_none() {
            let mut columns: Vec<(String, u32)> = Vec::new();
            for (col, header) in self.headers.iter().filter(|(_, h)| !h.is_null()) {
                let name = py::to_str(header);
                match columns.iter_mut().find(|(n, _)| *n == name) {
                    Some(found) => found.1 = *col,
                    None => columns.push((name, *col)),
                }
            }
            if let Some(key) = self.spec.headers.iter().find(|k| !columns.iter().any(|(n, _)| n == *k)) {
                return Err(RowsError::Missing(key));
            }
            self.columns = Some(columns);
        }
        Ok(self.columns.as_deref().unwrap_or_default())
    }

    fn take(&mut self, row: u32, col: u32, value: Value) -> Result<(), RowsError> {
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
    fn flush(&mut self) -> Result<(), RowsError> {
        let Some((_, cells)) = self.row.take() else { return Ok(()) };
        let columns = self.columns()?;
        let row: Row =
            columns.iter().map(|(name, col)| (name.clone(), cells.get(col).cloned().unwrap_or(Value::Null))).collect();
        if !row.values().any(py::truthy) {
            return Ok(());
        }
        if self.out.len() == self.spec.rows {
            return Err(RowsError::Rows);
        }
        self.out.push(row);
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<Row>, RowsError> {
        self.columns()?;
        self.flush()?;
        Ok(self.out)
    }
}
