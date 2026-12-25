//! `.xlsx` workbooks: reading an upload's first sheet one cell at a time,
//! with cells as openpyxl reads them, and writing a small workbook in
//! memory. Shared by the achievement bulk issue and the organisation import
//! and its template.
//!
//! A sheet is never read as one range: a range spans every row and column
//! from the first cell to the last, so two far-apart cells would need
//! billions. [`first_sheet_cells`] reads cell by cell and stops past a cap.

use std::fmt::Write as _;
use std::io::{Cursor, Write};

use calamine::{Data, Reader, Xlsx};
use serde_json::{Value, json};
use zip::write::SimpleFileOptions;

/// The spreadsheet content type.
pub const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// Why reading a sheet's cells stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum CellsError<E> {
    /// Not a readable `.xlsx` workbook, or it has no sheet.
    Unreadable,
    /// More cells than the cap.
    TooMany,
    /// The caller refused a cell.
    Refused(E),
}

/// A cell as openpyxl reads it: whole numbers are integers, blank cells
/// `null`, dates their text.
///
/// ```
/// use calamine::Data;
/// use platform::sheet::cell;
/// use serde_json::json;
/// assert_eq!(cell(&Data::Float(12.0)), json!(12));
/// assert_eq!(cell(&Data::Float(1.5)), json!(1.5));
/// assert_eq!(cell(&Data::Float(1e16)), json!(1e16));
/// assert_eq!(cell(&Data::Empty), json!(null));
/// assert_eq!(cell(&Data::String("x".into())), json!("x"));
/// assert_eq!(cell(&Data::Bool(true)), json!(true));
/// ```
#[allow(clippy::cast_possible_truncation)]
pub fn cell(d: &Data) -> Value {
    match d {
        Data::Empty => Value::Null,
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => json!(s),
        Data::Int(i) => json!(i),
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => json!(*f as i64),
        Data::Float(f) => json!(f),
        Data::Bool(b) => json!(b),
        Data::DateTime(d) => json!(d.to_string()),
        Data::Error(e) => json!(e.to_string()),
    }
}

/// Reads the first sheet of `bytes` one cell at a time, handing `take`
/// each cell's 0-based row, column and [`cell`] value in sheet order, and
/// refuses past `max_cells` cells. The number of cells read.
///
/// # Errors
/// [`CellsError`]; `take`'s refusal stops the read.
pub fn first_sheet_cells<E>(
    bytes: &[u8],
    max_cells: usize,
    mut take: impl FnMut(u32, u32, Value) -> Result<(), E>,
) -> Result<usize, CellsError<E>> {
    let mut book = Xlsx::new(Cursor::new(bytes)).map_err(|_| CellsError::Unreadable)?;
    let name = book.sheet_names().first().cloned().ok_or(CellsError::Unreadable)?;
    let mut cells = book.worksheet_cells_reader(&name).map_err(|_| CellsError::Unreadable)?;
    let mut read = 0;
    while let Some(c) = cells.next_cell().map_err(|_| CellsError::Unreadable)? {
        read += 1;
        if read > max_cells {
            return Err(CellsError::TooMany);
        }
        let (row, col) = c.get_position();
        take(row, col, cell(&Data::from(c.get_value().clone()))).map_err(CellsError::Refused)?;
    }
    Ok(read)
}

/// One sheet to write: its name and its rows, row 1 bold.
#[derive(Debug, Clone)]
pub struct Sheet<'a> {
    /// The sheet's name.
    pub name: &'a str,
    /// Rows of cells; `null` cells are left out.
    pub rows: Vec<Vec<Value>>,
}

/// Text valid in XML 1.0, escaped.
///
/// ```
/// assert_eq!(platform::sheet::escape("a<b & \"c\"\u{1}"), "a&lt;b &amp; &quot;c&quot;");
/// ```
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

/// Column `n` (0-based) as a sheet names it.
///
/// ```
/// use platform::sheet::column;
/// assert_eq!((column(0), column(25), column(26), column(701), column(702)), ("A".into(), "Z".into(), "AA".into(), "ZZ".into(), "AAA".into()));
/// ```
pub fn column(n: usize) -> String {
    let mut n = n + 1;
    let mut out = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push(char::from(b'A' + u8::try_from(rem).unwrap_or(0)));
        n = (n - 1) / 26;
    }
    out.iter().rev().collect()
}

/// One sheet's XML.
fn sheet_xml(rows: &[Vec<Value>]) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for (r, cells) in rows.iter().enumerate() {
        let _ = write!(xml, r#"<row r="{}">"#, r + 1);
        let style = if r == 0 { r#" s="1""# } else { "" };
        for (c, value) in cells.iter().enumerate() {
            let at = format!("{}{}", column(c), r + 1);
            match value {
                Value::Null => {}
                Value::Number(n) => {
                    let _ = write!(xml, r#"<c r="{at}"{style}><v>{n}</v></c>"#);
                }
                Value::Bool(b) => {
                    let _ = write!(xml, r#"<c r="{at}"{style} t="b"><v>{}</v></c>"#, u8::from(*b));
                }
                other => {
                    let text = escape(&crate::py::to_str(other));
                    let _ = write!(
                        xml,
                        r#"<c r="{at}"{style} t="inlineStr"><is><t xml:space="preserve">{text}</t></is></c>"#
                    );
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

const CONTENT_TYPES_HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#;
const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs></styleSheet>"#;
const SHEET_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
const SHEET_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet";
const STYLES_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles";

/// A workbook of `sheets`, in order, as `.xlsx` bytes (stored, not
/// compressed).
///
/// # Errors
/// A failed write to the in-memory archive.
pub fn workbook(sheets: &[Sheet<'_>]) -> zip::result::ZipResult<Vec<u8>> {
    let mut types = String::from(CONTENT_TYPES_HEAD);
    let mut book = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>"#,
    );
    let mut rels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for (i, sheet) in sheets.iter().enumerate() {
        let n = i + 1;
        let _ = write!(types, r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="{SHEET_TYPE}"/>"#);
        let _ = write!(book, r#"<sheet name="{}" sheetId="{n}" r:id="rId{n}"/>"#, escape(sheet.name));
        let _ = write!(rels, r#"<Relationship Id="rId{n}" Type="{SHEET_REL}" Target="worksheets/sheet{n}.xml"/>"#);
    }
    let styles_id = sheets.len() + 1;
    let _ = write!(rels, r#"<Relationship Id="rId{styles_id}" Type="{STYLES_REL}" Target="styles.xml"/>"#);
    types.push_str("</Types>");
    book.push_str("</sheets></workbook>");
    rels.push_str("</Relationships>");
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut put = |name: &str, body: &str| -> zip::result::ZipResult<()> {
        zip.start_file(name, options)?;
        zip.write_all(body.as_bytes())?;
        Ok(())
    };
    put("[Content_Types].xml", &types)?;
    put("_rels/.rels", ROOT_RELS)?;
    put("xl/workbook.xml", &book)?;
    put("xl/_rels/workbook.xml.rels", &rels)?;
    put("xl/styles.xml", STYLES)?;
    for (i, sheet) in sheets.iter().enumerate() {
        put(&format!("xl/worksheets/sheet{}.xml", i + 1), &sheet_xml(&sheet.rows))?;
    }
    Ok(zip.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workbook whose first sheet holds `rows`, and a second sheet.
    fn book(rows: Vec<Vec<Value>>) -> Vec<u8> {
        let second = Sheet { name: "Other", rows: vec![vec![json!("never read")]] };
        workbook(&[Sheet { name: "First & <one>", rows }, second]).unwrap()
    }

    /// Every cell of the first sheet of `bytes`, as `(row, column, value)`.
    fn every(bytes: &[u8], max: usize) -> Result<Vec<(u32, u32, Value)>, CellsError<()>> {
        let mut seen = Vec::new();
        first_sheet_cells(bytes, max, |r, c, v| {
            seen.push((r, c, v));
            Ok(())
        })
        .map(|n| {
            assert_eq!(n, seen.len(), "the count is the cells handed over");
            seen
        })
    }

    #[test]
    fn the_first_sheet_is_read_cell_by_cell_as_written() {
        let bytes = book(vec![
            vec![json!("title"), json!("n")],
            vec![json!("a <b> & \"c\""), json!(3), json!(true)],
            vec![Value::Null, json!(2.5)],
        ]);
        let want = vec![
            (0, 0, json!("title")),
            (0, 1, json!("n")),
            (1, 0, json!("a <b> & \"c\"")),
            (1, 1, json!(3)),
            (1, 2, json!(true)),
            (2, 1, json!(2.5)),
        ];
        assert_eq!(every(&bytes, 100), Ok(want), "null cells are left out; the second sheet is not read");
        assert_eq!(every(&book(Vec::new()), 100), Ok(Vec::new()));
    }

    #[test]
    fn past_the_cap_and_unreadable_files_are_refused() {
        let bytes = book(vec![vec![json!("a"), json!("b")], vec![json!("c")]]);
        assert_eq!(every(&bytes, 3).map(|c| c.len()), Ok(3));
        assert_eq!(every(&bytes, 2), Err(CellsError::TooMany));
        assert_eq!(every(b"not a workbook", 10), Err(CellsError::Unreadable));
        assert_eq!(every(&workbook(&[]).unwrap(), 10), Err(CellsError::Unreadable), "no sheet");
    }

    #[test]
    fn a_refused_cell_stops_the_read() {
        let bytes = book(vec![vec![json!("a"), json!("stop"), json!("c")]]);
        let mut seen = 0;
        let got = first_sheet_cells(&bytes, 10, |_, _, v| {
            seen += 1;
            if v == json!("stop") { Err("no") } else { Ok(()) }
        });
        assert_eq!((got, seen), (Err(CellsError::Refused("no")), 2));
    }

    #[test]
    fn cells_read_as_openpyxl_reads_them() {
        assert_eq!(cell(&Data::Int(3)), json!(3));
        assert_eq!(cell(&Data::Bool(false)), json!(false));
        assert_eq!(cell(&Data::Float(-2.0)), json!(-2));
        assert_eq!(cell(&Data::Float(-2.5)), json!(-2.5));
        assert_eq!(cell(&Data::Float(1e16)), json!(1e16), "too big for an exact integer");
        assert_eq!(cell(&Data::DateTimeIso("2026-01-01".into())), json!("2026-01-01"));
    }

    #[test]
    fn row_one_is_bold_and_the_sheets_keep_their_order() {
        let bytes = book(vec![vec![json!("h")], vec![json!("v")]]);
        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes[..])).unwrap();
        let mut xml = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("xl/worksheets/sheet1.xml").unwrap(), &mut xml).unwrap();
        assert!(xml.contains(r#"<c r="A1" s="1" t="inlineStr">"#) && xml.contains(r#"<c r="A2" t="inlineStr">"#));
        let names = Xlsx::new(Cursor::new(&bytes[..])).unwrap().sheet_names();
        assert_eq!(names, ["First & <one>", "Other"]);
    }
}
