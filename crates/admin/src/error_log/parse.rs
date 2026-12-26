//! `logHandler` (`api/dashboard/error_log/log_helper.py`): reads
//! `error.log` as the middleware writes it (`log_request_exception`,
//! format `"{asctime} {levelname} {message}"`), groups the exception
//! entries by error id and keeps what the graph shows.
//!
//! An entry starts with a `<asctime> ERROR EXCEPTION INFO:` line and runs to
//! the next log record (Django ran it to the next entry, other records
//! included); a `<asctime> ERROR PATCHED : <id>` line hides the id's older
//! entries. Record lines count only at the start of a line (W5-ERR-2). An
//! `AUTH` or `BODY` that is not JSON is kept as text (W5-ERR-6). Secret
//! values are masked before anything is grouped (W5-ERR-1).

use std::collections::HashMap;

use chrono::NaiveDateTime;
use serde_json::{Map, Value};

use super::mask::{mask_json, mask_text};

/// The `asctime` at the start of `line` (`2026-12-20 10:00:00,123`).
///
/// ```
/// use admin::error_log::parse::stamp;
/// assert_eq!(stamp("2026-12-20 10:00:00,123 ERROR x").unwrap().to_string(), "2026-12-20 10:00:00.123");
/// assert!(stamp("2026-13-20 10:00:00,123 ERROR").is_none() && stamp("x2026-12-20 10:00:00,123").is_none());
/// assert!(stamp("2026-12-20 10:00:00.123 ERROR").is_none() && stamp("2026-12-20").is_none());
/// ```
pub fn stamp(line: &str) -> Option<NaiveDateTime> {
    const SHAPE: &[u8; 23] = b"0000-00-00 00:00:00,000";
    let head = line.as_bytes().get(..23)?;
    let shaped = head.iter().zip(SHAPE).all(|(c, s)| if *s == b'0' { c.is_ascii_digit() } else { c == s });
    if !shaped {
        return None;
    }
    NaiveDateTime::parse_from_str(&line[..23], "%Y-%m-%d %H:%M:%S,%3f").ok()
}

/// The levels Python's logging writes.
const LEVELS: [&str; 5] = ["DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"];

/// Whether `line` starts a log record (`<asctime> <LEVEL> …`).
///
/// ```
/// use admin::error_log::parse::is_record;
/// assert!(is_record("2026-12-20 10:00:00,123 ERROR Internal Server Error: /x/"));
/// assert!(is_record("2026-12-20 10:00:00,123 INFO x") && !is_record("2026-12-20 10:00:00,123 NOTE x"));
/// assert!(!is_record("2026-12-20 10:00:00,123 ERROR") && !is_record(" 2026-12-20 10:00:00,123 ERROR x"));
/// ```
pub fn is_record(line: &str) -> bool {
    stamp(line).is_some()
        && line[23..]
            .strip_prefix(' ')
            .is_some_and(|rest| LEVELS.iter().any(|l| rest.strip_prefix(l).is_some_and(|r| r.starts_with(' '))))
}

/// The time of an exception entry's first line.
fn exception_start(line: &str) -> Option<NaiveDateTime> {
    stamp(line).filter(|_| line[23..].starts_with(" ERROR EXCEPTION INFO:"))
}

/// The id and time of a `PATCHED` line: the run of word characters after
/// `PATCHED : `, as Python's `\w+` reads it.
///
/// ```
/// use admin::error_log::parse::patch_line;
/// let (id, _) = patch_line("2026-12-20 10:00:00,123 ERROR PATCHED : ab_12 trailing").unwrap();
/// assert_eq!(id, "ab_12");
/// assert!(patch_line("2026-12-20 10:00:00,123 ERROR PATCHED : ").is_none());
/// assert!(patch_line("x 2026-12-20 10:00:00,123 ERROR PATCHED : ab").is_none());
/// ```
pub fn patch_line(line: &str) -> Option<(&str, NaiveDateTime)> {
    let at = stamp(line)?;
    let rest = line[23..].strip_prefix(" ERROR PATCHED : ")?;
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    (end > 0).then(|| (&rest[..end], at))
}

/// One exception entry, masked.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// `ID:`.
    pub id: Option<String>,
    /// The first line's time.
    pub timestamp: NaiveDateTime,
    /// `TYPE:`, `MESSAGE:`, `METHOD:`, `PATH:`.
    pub text: [Option<String>; 4],
    /// `AUTH:` and `BODY:`: JSON, or the text when it is not JSON.
    pub data: [Option<Value>; 2],
    /// `TRACEBACK:` to the end of the entry.
    pub traceback: Option<String>,
}

impl Entry {
    /// `PATH:`.
    pub fn path(&self) -> Option<&str> {
        self.text[3].as_deref()
    }
}

/// The text after the first `start` at or after `*from`, up to the next
/// `end` (at least one character in between, as `(.+?)` takes); `*from`
/// moves to that `end`, so the next field is read after this one.
fn between<'a>(entry: &'a str, from: &mut usize, start: &str, end: &str) -> Option<&'a str> {
    let begin = *from + entry[*from..].find(start)? + start.len();
    let first = entry[begin..].chars().next()?;
    let stop = begin + first.len_utf8() + entry[begin + first.len_utf8()..].find(end)?;
    *from = stop;
    Some(&entry[begin..stop])
}

/// `AUTH` or `BODY` text as `json.loads` read it, masked; the masked text
/// when it is not JSON.
fn data(text: &str) -> Value {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            mask_json(&mut value);
            value
        }
        Err(_) => Value::String(mask_text(text)),
    }
}

/// The fields of one entry's text (its first line included).
///
/// ```
/// use admin::error_log::parse::entry;
/// let e = entry("2026-12-20 10:00:00,123 ERROR EXCEPTION INFO:\nID: abc\nTYPE: KeyError\nMESSAGE: 'x'\n\
///                METHOD: GET\nPATH: /api/v1/x/\nAUTH: \n{\"muid\": \"m@mulearn\"}\nBODY: \nNo body\nTRACEBACK: tb\n");
/// assert_eq!(e.id.as_deref(), Some("abc"));
/// assert_eq!(e.text[0].as_deref(), Some("KeyError"));
/// assert_eq!(e.path(), Some("/api/v1/x/"));
/// assert_eq!(e.data[0], Some(serde_json::json!({"muid": "m@mulearn"})));
/// assert_eq!(e.data[1], Some(serde_json::json!("No body")));
/// assert_eq!(e.traceback.as_deref(), Some("tb\n"));
/// ```
pub fn entry(text: &str) -> Entry {
    let timestamp = stamp(text).unwrap_or_default();
    let mut from = 0;
    let id = between(text, &mut from, "ID: ", "\nTYPE:").map(str::to_owned);
    let mut field = |start: &str, end: &str| between(text, &mut from, start, end).map(mask_text);
    let text_fields = [
        field("TYPE: ", "\nMESSAGE:"),
        field("MESSAGE: ", "\nMETHOD:"),
        field("METHOD: ", "\nPATH:"),
        field("PATH: ", "\nAUTH:"),
    ];
    let auth = between(text, &mut from, "AUTH: \n", "\nBODY:").map(data);
    let body = between(text, &mut from, "BODY: \n", "\nTRACEBACK:").map(data);
    let traceback = text[from..].find("TRACEBACK: ").and_then(|at| {
        let rest = &text[from + at + "TRACEBACK: ".len()..];
        (!rest.is_empty()).then(|| mask_text(rest))
    });
    Entry { id, timestamp, text: text_fields, data: [auth, body], traceback }
}

/// What one read of the log holds: every entry in file order and the
/// latest patch time of each patched id.
#[derive(Debug, Default)]
pub struct Log {
    /// The exception entries, oldest first.
    pub entries: Vec<Entry>,
    /// `id → time` of its last `PATCHED` line.
    pub patches: HashMap<String, NaiveDateTime>,
    /// Distinct `"muid": "…@mulearn",` values, as Django counted them.
    pub muids: usize,
}

/// The muid a `"muid": "<…@mulearn>",` line names, as Django's
/// `\n *"muid" *: * "(.+?@mulearn)",` reads it.
///
/// ```
/// use admin::error_log::parse::muid_line;
/// assert_eq!(muid_line("    \"muid\": \"a.b@mulearn\","), Some("a.b@mulearn"));
/// assert_eq!(muid_line("\"muid\" :  \"x@mulearn\", \"y@mulearn\","), Some("x@mulearn"));
/// assert_eq!(muid_line("    \"muid\":\"a@mulearn\","), None);
/// assert_eq!(muid_line("    \"muid\": \"@mulearn\","), None);
/// assert_eq!(muid_line("  x \"muid\": \"a@mulearn\","), None);
/// ```
pub fn muid_line(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(' ').strip_prefix("\"muid\"")?.trim_start_matches(' ').strip_prefix(':')?;
    let value = rest.trim_start_matches(' ');
    if value.len() == rest.len() {
        return None;
    }
    let value = value.strip_prefix('"')?;
    let first = value.chars().next()?.len_utf8();
    let at = first + value[first..].find("@mulearn\",")?;
    Some(&value[..at + "@mulearn".len()])
}

/// Reads `text`: the exception entries, the patches and the muids.
///
/// ```
/// use admin::error_log::parse::read;
/// let log = read("2026-12-20 10:00:00,000 ERROR EXCEPTION INFO:\nID: a\nTYPE: T\nnot a header 2026-12-20 10:00:00,000 \
///                 ERROR EXCEPTION INFO:\n2026-12-20 11:00:00,000 ERROR PATCHED : a\n");
/// assert_eq!(log.entries.len(), 1);
/// assert_eq!(log.patches.len(), 1);
/// ```
pub fn read(text: &str) -> Log {
    let mut log = Log::default();
    let mut muids = std::collections::HashSet::new();
    let mut start: Option<usize> = None;
    let mut at = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        let bare = line.strip_suffix('\n').unwrap_or(line);
        if is_record(bare) {
            if let Some(s) = start.take() {
                log.entries.push(entry(&text[s..at]));
            }
            if exception_start(bare).is_some() {
                start = Some(at);
            } else if let Some((id, when)) = patch_line(bare) {
                log.patches.insert(id.to_owned(), when);
            }
        } else if n > 0
            && let Some(muid) = muid_line(bare)
        {
            muids.insert(muid);
        }
        at += line.len();
    }
    if let Some(s) = start {
        log.entries.push(entry(&text[s..]));
    }
    log.muids = muids.len();
    log
}

impl Log {
    /// Whether an occurrence is older than its id's last patch.
    fn patched(&self, e: &Entry) -> bool {
        e.id.as_ref().and_then(|id| self.patches.get(id)).is_some_and(|at| e.timestamp < *at)
    }

    /// `parse_logs()`: one object per error id, the newest id first; each
    /// field lists its distinct truthy values, newest first; occurrences
    /// older than the id's last patch are left out.
    pub fn grouped(&self) -> Vec<Value> {
        const KEYS: [&str; 8] = ["timestamp", "type", "message", "method", "path", "auth", "body", "traceback"];
        let mut order: Vec<Option<&str>> = Vec::new();
        let mut groups: HashMap<Option<&str>, [Vec<Value>; 8]> = HashMap::new();
        for e in self.entries.iter().rev().filter(|e| !self.patched(e)) {
            let id = e.id.as_deref();
            let lists = groups.entry(id).or_insert_with(|| {
                order.push(id);
                Default::default()
            });
            let text = |v: &Option<String>| v.clone().map(Value::String);
            let values = [
                Some(Value::String(platform::time::py_isoformat(e.timestamp))),
                text(&e.text[0]),
                text(&e.text[1]),
                text(&e.text[2]),
                text(&e.text[3]),
                e.data[0].clone(),
                e.data[1].clone(),
                text(&e.traceback),
            ];
            for (list, value) in lists.iter_mut().zip(values) {
                if let Some(v) = value.filter(platform::py::truthy)
                    && !list.contains(&v)
                {
                    list.push(v);
                }
            }
        }
        order
            .into_iter()
            .map(|id| {
                let lists = groups.remove(&id).unwrap_or_default();
                let mut row = Map::new();
                row.insert("id".to_owned(), id.map_or(Value::Null, |i| Value::String(i.to_owned())));
                for (key, list) in KEYS.iter().zip(lists) {
                    row.insert((*key).to_owned(), Value::Array(list));
                }
                Value::Object(row)
            })
            .collect()
    }

    /// `get_urls_heatmap()`: hits per logged path, every entry counted, in
    /// the order paths first appear (W5-ERR-7).
    pub fn heatmap(&self) -> Map<String, Value> {
        let mut hits: Map<String, Value> = Map::new();
        for path in self.entries.iter().filter_map(Entry::path) {
            let n = hits.get(path).and_then(Value::as_u64).unwrap_or(0);
            hits.insert(path.to_owned(), Value::from(n + 1));
        }
        hits
    }

    /// The newest entry's time (W5-ERR-7).
    pub fn last_incident(&self) -> Option<NaiveDateTime> {
        self.entries.last().map(|e| e.timestamp)
    }
}

#[cfg(test)]
mod tests;
