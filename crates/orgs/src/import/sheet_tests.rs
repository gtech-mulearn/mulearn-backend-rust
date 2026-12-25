use std::io::Cursor;

use serde_json::{Value, json};

use super::*;
use platform::sheet::{Sheet as Written, workbook};

fn book(rows: Vec<Vec<Value>>) -> Vec<u8> {
    workbook(&[Written { name: "Orgs", rows }]).unwrap()
}

fn header() -> Vec<Value> {
    HEADERS.map(Value::from).to_vec()
}

#[test]
fn rows_map_every_named_column_and_skip_blank_rows() {
    let bytes = book(vec![
        vec![json!("title"), json!("code"), json!("org_type"), json!("affiliation"), json!("district"), json!("note")],
        vec![json!("T1"), json!("C1"), json!("College"), json!("KTU"), json!("Ernakulam"), Value::Null],
        vec![Value::Null, json!(""), json!(0)],
        vec![json!(12.0), json!(1.5), Value::Null, Value::Null, Value::Null, json!(true)],
    ]);
    let rows = rows(&bytes).unwrap();
    assert_eq!(rows.len(), 2, "the row of falsy cells is dropped");
    assert_eq!(
        Value::Object(rows[0].clone()),
        json!({"title": "T1", "code": "C1", "org_type": "College", "affiliation": "KTU", "district": "Ernakulam", "note": null})
    );
    let keys: Vec<&str> = rows[0].keys().map(String::as_str).collect();
    assert_eq!(keys, ["title", "code", "org_type", "affiliation", "district", "note"], "in column order");
    assert_eq!(rows[1]["title"], json!(12), "whole numbers are integers");
    assert_eq!(rows[1]["code"], json!(1.5));
}

#[test]
fn a_repeated_header_reads_its_last_column_in_its_first_place() {
    let mut head = header();
    head.push(json!("title"));
    let bytes =
        book(vec![head, vec![json!("first"), json!("c"), json!("School"), Value::Null, json!("d"), json!("last")]]);
    let rows = rows(&bytes).unwrap();
    assert_eq!(rows[0]["title"], json!("last"));
    assert_eq!(rows[0].keys().next().map(String::as_str), Some("title"));
}

#[test]
fn headers_are_checked_in_djangos_order() {
    let bytes = book(vec![vec![json!("district"), json!("code")], vec![json!("x"), json!("y")]]);
    assert_eq!(rows(&bytes), Err(SheetError::Missing("title")));
    let bytes = book(vec![vec![json!("title"), json!("Code")]]);
    assert_eq!(rows(&bytes), Err(SheetError::Missing("code")), "compared exactly");
    let bytes = book(vec![vec![json!("title"), json!("code"), json!("org_type"), json!("affiliation")]]);
    assert_eq!(rows(&bytes), Err(SheetError::Missing("district")));
    assert_eq!(rows(&book(vec![header()])), Ok(Vec::new()), "headers alone: no rows");
    let blank_first = book(vec![vec![], header()]);
    assert_eq!(rows(&blank_first), Err(SheetError::Missing("title")), "the headers are row 1");
}

#[test]
fn an_empty_sheet_and_a_bad_file_are_refused() {
    assert_eq!(rows(&book(vec![])), Err(SheetError::Empty));
    assert_eq!(rows(b"not a workbook"), Err(SheetError::Unreadable));
    assert_eq!(rows(&[]), Err(SheetError::Unreadable));
}

#[test]
fn every_limit_is_kept() {
    let data = |n: usize| {
        let mut r = vec![header()];
        r.extend((0..n).map(|i| vec![json!(format!("t{i}")), json!(format!("c{i}"))]));
        book(r)
    };
    let limits = |unpacked, cells, rows| Limits { unpacked, cells, rows };
    let three = data(3);
    assert_eq!(rows_within(&three, limits(MAX_UNPACKED, 100, 3)).map(|r| r.len()), Ok(3));
    assert_eq!(rows_within(&three, limits(MAX_UNPACKED, 100, 2)), Err(SheetError::Rows));
    assert_eq!(rows_within(&three, limits(MAX_UNPACKED, 11, 3)).map(|r| r.len()), Ok(3), "5 + 3 x 2 cells");
    assert_eq!(rows_within(&three, limits(MAX_UNPACKED, 10, 3)), Err(SheetError::Cells));
    let unpacked = {
        let mut archive = zip::ZipArchive::new(Cursor::new(&three[..])).unwrap();
        (0..archive.len()).map(|i| archive.by_index(i).unwrap().size()).sum::<u64>()
    };
    assert!(rows_within(&three, limits(unpacked, 100, 3)).is_ok());
    assert_eq!(rows_within(&three, limits(unpacked - 1, 100, 3)), Err(SheetError::Unpacked));
    assert_eq!(
        (Limits::DEFAULT.unpacked, Limits::DEFAULT.cells, Limits::DEFAULT.rows),
        (MAX_UNPACKED, MAX_CELLS, MAX_ROWS)
    );
}

#[test]
fn the_default_limits_are_the_rulings() {
    assert_eq!((MAX_ROWS, MAX_CELLS, MAX_UNPACKED), (5000, 200_000, 52_428_800));
    let mut r = vec![header()];
    r.extend((0..=MAX_ROWS).map(|i| vec![json!(i + 1)]));
    assert_eq!(rows(&book(r.clone())), Err(SheetError::Rows));
    r.pop();
    assert_eq!(rows(&book(r)).map(|r| r.len()), Ok(MAX_ROWS));
}

#[test]
fn every_refusal_has_its_text() {
    assert_eq!(SheetError::Unreadable.message(), "The file is not a readable .xlsx workbook.");
    assert_eq!(SheetError::Unpacked.message(), "A workbook may unpack to at most 50 MiB.");
    assert_eq!(SheetError::Cells.message(), "A file may hold at most 200000 cells.");
    assert_eq!(SheetError::Missing("title").message(), "title does not exist in the file.");
}
