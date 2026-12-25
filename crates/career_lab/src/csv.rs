//! Reading an uploaded CSV as Python's `csv.DictReader` over
//! `io.StringIO(text)` reads it (the excel dialect, not strict): `,`
//! between fields, `"` around a field that may hold `,`, quotes and line
//! breaks, `""` for a quote inside one, text after a closing quote kept, a
//! quote inside an unquoted field kept. The first record names the
//! columns; empty lines after it are skipped; a short row's missing columns
//! are null, a long row's extra cells are dropped.
//!
//! Python refused a lone `\r` inside an unquoted field; here it ends the
//! record, as `\n` and `\r\n` do.

/// The reader's states (`_csv.c`'s).
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    StartRecord,
    StartField,
    InField,
    Quoted,
    QuoteInQuoted,
}

/// Every record of `text`; an empty line is an empty record.
///
/// ```
/// use career_lab::csv::records;
/// assert_eq!(records("a,\"b,c\"\r\n\n\"say \"\"hi\"\"\"x,\n"), vec![
///     vec!["a".to_owned(), "b,c".to_owned()],
///     vec![],
///     vec!["say \"hi\"x".to_owned(), String::new()],
/// ]);
/// ```
pub fn records(text: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut state = State::StartRecord;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let newline = c == '\n' || c == '\r';
        if newline && c == '\r' && state != State::Quoted && chars.peek() == Some(&'\n') {
            chars.next();
        }
        state = match (state, c) {
            (State::StartRecord, _) if newline => {
                out.push(Vec::new());
                State::StartRecord
            }
            (State::Quoted, '"') => State::QuoteInQuoted,
            (State::Quoted, _) => {
                field.push(c);
                State::Quoted
            }
            (State::QuoteInQuoted, '"') => {
                field.push('"');
                State::Quoted
            }
            (State::StartRecord | State::StartField, '"') => State::Quoted,
            (_, ',') => {
                row.push(std::mem::take(&mut field));
                State::StartField
            }
            (_, _) if newline => {
                row.push(std::mem::take(&mut field));
                out.push(std::mem::take(&mut row));
                State::StartRecord
            }
            (_, _) => {
                field.push(c);
                State::InField
            }
        };
    }
    if state != State::StartRecord {
        row.push(field);
        out.push(row);
    }
    out
}

/// A data row: its number as Django counted it (the header is row 1) and
/// each column's cell, `None` when the row was short.
#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    /// Django's row number.
    pub number: usize,
    /// `(column, cell)` in the header's order.
    pub cells: Vec<(String, Option<String>)>,
}

/// The header and the data rows of `text`.
///
/// ```
/// use career_lab::csv::dict_rows;
/// let (header, rows) = dict_rows("role,lastdate\n\nDev\nOps,2027-01-01,extra\n");
/// assert_eq!(header, ["role", "lastdate"]);
/// assert_eq!(rows[0].number, 2);
/// assert_eq!(rows[0].cells[1], ("lastdate".to_owned(), None));
/// assert_eq!(rows[1].number, 3);
/// assert_eq!(rows[1].cells.len(), 2);
/// ```
pub fn dict_rows(text: &str) -> (Vec<String>, Vec<Row>) {
    let mut all = records(text).into_iter();
    let header = all.next().unwrap_or_default();
    let rows = all
        .filter(|r| !r.is_empty())
        .enumerate()
        .map(|(i, r)| {
            let mut cells = r.into_iter();
            Row { number: i + 2, cells: header.iter().map(|h| (h.clone(), cells.next())).collect() }
        })
        .collect();
    (header, rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn owned(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter().map(|r| r.iter().map(|c| (*c).to_owned()).collect()).collect()
    }

    #[test]
    fn line_breaks_end_records_unless_quoted() {
        assert_eq!(records("a\rb\r\nc\n"), owned(&[&["a"], &["b"], &["c"]]));
        assert_eq!(records("\"a\r\nb\",c"), owned(&[&["a\r\nb", "c"]]));
        assert_eq!(records(""), Vec::<Vec<String>>::new());
        assert_eq!(records("\n\n"), vec![Vec::<String>::new(), Vec::new()]);
    }

    #[test]
    fn quotes_follow_the_lenient_excel_dialect() {
        assert_eq!(records("a\"b,\"c\"d\n"), owned(&[&["a\"b", "cd"]]));
        assert_eq!(records("\"open"), owned(&[&["open"]]));
        assert_eq!(records(",\n"), owned(&[&["", ""]]));
        assert_eq!(records("\"\"\n"), owned(&[&[""]]));
    }

    #[test]
    fn an_empty_first_line_is_an_empty_header() {
        let (header, rows) = dict_rows("\nDev\n");
        assert_eq!(header, Vec::<String>::new());
        assert_eq!(rows, vec![Row { number: 2, cells: vec![] }]);
    }

    proptest! {
        /// What `csv_export::line` writes reads back as the same cells.
        #[test]
        fn written_rows_read_back(cells in proptest::collection::vec("[a-z,\"\r\n ]{0,6}", 1..5)) {
            let text = platform::csv_export::line(&cells);
            let read = records(&text);
            let expected = if cells.len() == 1 && cells[0].is_empty() { vec![Vec::new()] } else { vec![cells] };
            prop_assert_eq!(read, expected);
        }
    }
}
