//! The import's file reader: Python's `csv.DictReader` over
//! `codecs.iterdecode(file, 'utf-8-sig')`, the excel dialect.
//!
//! - Lines end at `\n`, `\r\n` or `\r` (Django's file iteration); a leading
//!   byte-order mark is dropped; text that is not UTF-8, a NUL character or
//!   a field over 131,072 characters is an unreadable file, as `csv` and
//!   the decoder raised.
//! - The first record names the fields; blank lines are skipped; a long
//!   row's extra cells sit under the key `null` (DictReader's `restkey`).
//! - A short row's missing cells read as empty text (W4-MED-7): Django gave
//!   them `None`, and a row missing its `content_type` cell answered 500.
//! - Only the header and the first `max_rows` rows are read, so an
//!   oversized file is refused without being read in full.

/// `csv.field_size_limit()`'s default.
pub const FIELD_LIMIT: usize = 128 * 1024;

/// The file could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// One data row, as DictReader gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    /// `(field, cell)`: each field once, at its first column, with the cell
    /// of its last column (a dict built from repeated keys).
    pub cells: Vec<(String, String)>,
    /// The cells past the header's last field.
    pub rest: Option<Vec<String>>,
}

impl Row {
    /// The cell of `field`, if the header has it.
    pub fn get(&self, field: &str) -> Option<&str> {
        self.cells.iter().find(|(k, _)| k == field).map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    StartRecord,
    StartField,
    InField,
    InQuoted,
    QuoteInQuoted,
    EatCrnl,
}

/// The excel dialect's record parser (`_csv.c`, `strict=False`).
#[derive(Debug)]
struct Parser {
    state: State,
    field: String,
    /// The characters in `field`.
    len: usize,
    fields: Vec<String>,
}

impl Parser {
    fn save(&mut self) {
        self.fields.push(std::mem::take(&mut self.field));
        self.len = 0;
    }

    fn add(&mut self, c: char) -> Result<(), Unreadable> {
        if self.len >= FIELD_LIMIT {
            return Err(Unreadable);
        }
        self.field.push(c);
        self.len += 1;
        Ok(())
    }

    /// One character, or the end of a line (`None`).
    fn feed(&mut self, c: Option<char>) -> Result<(), Unreadable> {
        let newline = matches!(c, Some('\n' | '\r'));
        let after_end = if c.is_none() { State::StartRecord } else { State::EatCrnl };
        match self.state {
            State::StartRecord if c.is_none() => {}
            State::StartRecord if newline => self.state = State::EatCrnl,
            State::StartRecord | State::StartField => {
                self.state = State::StartField;
                match c {
                    None | Some('\n' | '\r') => {
                        self.save();
                        self.state = after_end;
                    }
                    Some('"') => self.state = State::InQuoted,
                    Some(',') => self.save(),
                    Some(ch) => {
                        self.add(ch)?;
                        self.state = State::InField;
                    }
                }
            }
            State::InField => match c {
                None | Some('\n' | '\r') => {
                    self.save();
                    self.state = after_end;
                }
                Some(',') => {
                    self.save();
                    self.state = State::StartField;
                }
                Some(ch) => self.add(ch)?,
            },
            State::InQuoted => match c {
                None => {}
                Some('"') => self.state = State::QuoteInQuoted,
                Some(ch) => self.add(ch)?,
            },
            State::QuoteInQuoted => match c {
                Some('"') => {
                    self.add('"')?;
                    self.state = State::InQuoted;
                }
                Some(',') => {
                    self.save();
                    self.state = State::StartField;
                }
                None | Some('\n' | '\r') => {
                    self.save();
                    self.state = after_end;
                }
                Some(ch) => {
                    self.add(ch)?;
                    self.state = State::InField;
                }
            },
            State::EatCrnl => match c {
                Some('\n' | '\r') => {}
                None => self.state = State::StartRecord,
                Some(_) => return Err(Unreadable),
            },
        }
        Ok(())
    }
}

/// The file's lines, each with its line ending (`bytes.splitlines(True)`).
fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = bytes;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = match rest.iter().position(|b| matches!(b, b'\n' | b'\r')) {
            Some(i) if rest[i] == b'\r' && rest.get(i + 1) == Some(&b'\n') => i + 2,
            Some(i) => i + 1,
            None => rest.len(),
        };
        let (line, tail) = rest.split_at(end);
        rest = tail;
        Some(line)
    })
}

/// The records of the file, at most `max` of them (blank ones skipped
/// after the first).
fn records(bytes: &[u8], max: usize) -> Result<Vec<Vec<String>>, Unreadable> {
    let bytes = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    let mut parser = Parser { state: State::StartRecord, field: String::new(), len: 0, fields: Vec::new() };
    let mut out: Vec<Vec<String>> = Vec::new();
    for line in lines(bytes) {
        if out.len() >= max {
            return Ok(out);
        }
        let text = std::str::from_utf8(line).map_err(|_| Unreadable)?;
        if text.contains('\0') {
            return Err(Unreadable);
        }
        for c in text.chars() {
            parser.feed(Some(c))?;
        }
        parser.feed(None)?;
        if parser.state == State::StartRecord {
            let record = std::mem::take(&mut parser.fields);
            if out.is_empty() || !record.is_empty() {
                out.push(record);
            }
        }
    }
    if out.len() < max && (!parser.field.is_empty() || parser.state == State::InQuoted) {
        parser.save();
        out.push(parser.fields);
    }
    Ok(out)
}

/// At most `max_rows` data rows after the header; none for an empty file.
///
/// ```
/// use media_content::csv_read::read;
/// let rows = read(b"\xef\xbb\xbftitle,date\r\nA,1\r\n\r\n\"B, b\",2,x\nC\n", 10).unwrap();
/// assert_eq!(rows.len(), 3);
/// assert_eq!(rows[0].get("title"), Some("A"));
/// assert_eq!((rows[1].get("title"), rows[1].rest.as_deref()), (Some("B, b"), Some(&["x".to_owned()][..])));
/// assert_eq!(rows[2].get("date"), Some(""));
/// assert!(read(b"", 10).unwrap().is_empty());
/// assert!(read(b"a\n\xff\n", 10).is_err());
/// ```
///
/// # Errors
/// [`Unreadable`].
pub fn read(bytes: &[u8], max_rows: usize) -> Result<Vec<Row>, Unreadable> {
    let mut records = records(bytes, max_rows.saturating_add(1))?.into_iter();
    let Some(header) = records.next() else { return Ok(Vec::new()) };
    Ok(records.map(|record| row(&header, record)).collect())
}

/// `DictReader`'s dict of one record.
fn row(header: &[String], mut record: Vec<String>) -> Row {
    let rest = (record.len() > header.len()).then(|| record.split_off(header.len()));
    let mut cells: Vec<(String, String)> = Vec::new();
    for (i, key) in header.iter().enumerate() {
        let value = record.get(i).cloned().unwrap_or_default();
        match cells.iter_mut().find(|(k, _)| k == key) {
            Some(cell) => cell.1 = value,
            None => cells.push((key.clone(), value)),
        }
    }
    Row { cells, rest }
}

#[cfg(test)]
#[path = "csv_read_tests.rs"]
mod tests;
