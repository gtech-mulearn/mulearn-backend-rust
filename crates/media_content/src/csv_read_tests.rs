use proptest::prelude::*;

use super::*;

fn cells(row: &Row) -> Vec<(&str, &str)> {
    row.cells.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

#[test]
fn quotes_commas_and_newlines_inside_quotes_are_field_text() {
    let rows = read(b"a,b\r\n\"x, \"\"y\"\"\",\"two\r\nlines\"\r\n", 10).unwrap();
    assert_eq!(cells(&rows[0]), [("a", "x, \"y\""), ("b", "two\r\nlines")]);
    let rows = read(b"a,b\n\"q\"tail,\"\"\n", 10).unwrap();
    assert_eq!(cells(&rows[0]), [("a", "qtail"), ("b", "")], "text after a closing quote joins the field");
    let rows = read(b"a\rb\rc", 10).unwrap();
    assert_eq!(rows.iter().map(|r| r.get("a").unwrap()).collect::<Vec<_>>(), ["b", "c"], "a lone \\r ends a line");
}

#[test]
fn an_unclosed_quote_runs_to_the_end_of_the_file() {
    let rows = read(b"a,b\n1,\"open\nstill", 10).unwrap();
    assert_eq!(cells(&rows[0]), [("a", "1"), ("b", "open\nstill")]);
}

#[test]
fn short_rows_get_empty_cells_and_long_rows_keep_the_rest() {
    let rows = read(b"a,b,c\n1\n1,2,3,4,\n", 10).unwrap();
    assert_eq!(cells(&rows[0]), [("a", "1"), ("b", ""), ("c", "")]);
    assert_eq!(rows[0].rest, None);
    assert_eq!(rows[1].rest, Some(vec!["4".to_owned(), String::new()]));
}

#[test]
fn a_repeated_header_keeps_its_first_place_and_last_cell() {
    let rows = read(b"a,b,a\n1,2,3\n", 10).unwrap();
    assert_eq!(cells(&rows[0]), [("a", "3"), ("b", "2")]);
}

#[test]
fn blank_lines_are_skipped_but_a_blank_first_line_is_an_empty_header() {
    let rows = read(b"a\n\n\r\n\n1\n", 10).unwrap();
    assert_eq!(rows.len(), 1);
    let rows = read(b"\na,b\n", 10).unwrap();
    assert_eq!((rows[0].cells.len(), rows[0].rest.clone()), (0, Some(vec!["a".to_owned(), "b".to_owned()])));
    assert_eq!(read(b"only,a,header\r\n", 10).unwrap().len(), 0);
}

#[test]
fn only_the_rows_asked_for_are_read() {
    let mut file = b"a\n".to_vec();
    for i in 0..50 {
        file.extend(format!("{i}\n").bytes());
    }
    file.extend(b"\xff\n");
    assert_eq!(read(&file, 5).unwrap().len(), 5, "the bad bytes are never read");
    assert_eq!(read(&file, 50).unwrap().len(), 50);
    assert_eq!(read(&file, 51), Err(Unreadable));
}

#[test]
fn bad_text_nul_and_huge_fields_are_unreadable() {
    assert_eq!(read(b"a\n\xc3\n", 10), Err(Unreadable));
    assert_eq!(read(b"a\nx\0y\n", 10), Err(Unreadable));
    let mut big = b"a\n".to_vec();
    big.resize(2 + FIELD_LIMIT, b'x');
    assert_eq!(read(&big, 10).unwrap()[0].get("a").map(str::len), Some(FIELD_LIMIT));
    big.push(b'x');
    assert_eq!(read(&big, 10), Err(Unreadable));
    assert!(read("a\nü\n".as_bytes(), 10).is_ok());
}

#[test]
fn lines_split_like_bytes_splitlines() {
    let got: Vec<&[u8]> = lines(b"a\r\nb\rc\nd").collect();
    assert_eq!(got, [&b"a\r\n"[..], b"b\r", b"c\n", b"d"]);
    assert_eq!(lines(b"").count(), 0);
}

proptest! {
    #[test]
    fn what_the_export_writes_the_import_reads(
        grid in prop::collection::vec(prop::collection::vec("[a-z ,\"\r\n]{0,6}", 3), 1..6)
    ) {
        let header = ["h1".to_owned(), "h2".to_owned(), "h3".to_owned()];
        let mut file = platform::csv_export::line(&header);
        for row in &grid {
            file.push_str(&platform::csv_export::line(row));
        }
        let rows = read(file.as_bytes(), 100).unwrap();
        // A row of three empty cells is written as ",," and read back as such.
        prop_assert_eq!(rows.len(), grid.len());
        for (got, sent) in rows.iter().zip(&grid) {
            let values: Vec<&str> = got.cells.iter().map(|(_, v)| v.as_str()).collect();
            prop_assert_eq!(values, sent.iter().map(String::as_str).collect::<Vec<_>>());
        }
    }

    #[test]
    fn reading_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let _ = read(&bytes, 3);
    }
}
