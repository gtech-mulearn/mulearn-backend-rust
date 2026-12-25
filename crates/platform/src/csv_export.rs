//! Django's `CommonUtils.generate_csv`: a CSV download sent with
//! `Content-Encoding: gzip`, written the way Python's `csv.DictWriter`
//! writes (the excel dialect: `,` between fields, `"` around a field only
//! when it holds `,`, `"`, `\r` or `\n`, quotes doubled, `\r\n` after each
//! row). No rows means an empty file, without a header, as in Django.
//!
//! Django built the whole file in memory with no cap. Here a [`Pages`]
//! source is read one page at a time and each page is compressed and sent
//! at once, so memory stays bounded however many rows there are.

use std::borrow::Cow;
use std::future::Future;
use std::io::Write;

use axum::body::Body;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_ENCODING, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::Value;

use crate::sql::{Arg, Where};

/// One page of rows, each row its cells in header order.
pub type Page = Vec<Vec<String>>;

/// A source of rows, read in pages until it gives `None`.
pub trait Pages: Send + 'static {
    /// The next page, or `None` when every row was given.
    fn next(&mut self) -> impl Future<Output = sqlx::Result<Option<Page>>> + Send;
}

/// Rows read before the download starts, sent as one page (a source whose
/// size is already bounded).
#[derive(Debug, Default)]
pub struct Ready(pub Option<Page>);

impl Pages for Ready {
    fn next(&mut self) -> impl Future<Output = sqlx::Result<Option<Page>>> + Send {
        std::future::ready(Ok(self.0.take()))
    }
}

/// One field as the excel dialect writes it.
///
/// ```
/// use platform::csv_export::field;
/// assert_eq!(field("plain"), "plain");
/// assert_eq!(field("a,b"), "\"a,b\"");
/// assert_eq!(field("say \"hi\""), "\"say \"\"hi\"\"\"");
/// assert_eq!(field("two\nlines"), "\"two\nlines\"");
/// ```
pub fn field(text: &str) -> Cow<'_, str> {
    if text.contains([',', '"', '\r', '\n']) {
        Cow::Owned(format!("\"{}\"", text.replace('"', "\"\"")))
    } else {
        Cow::Borrowed(text)
    }
}

/// One row, `\r\n` included.
///
/// ```
/// use platform::csv_export::line;
/// assert_eq!(line(&["a".into(), String::new(), "b,c".into()]), "a,,\"b,c\"\r\n");
/// ```
pub fn line(cells: &[String]) -> String {
    let mut out = cells.iter().map(|c| field(c)).collect::<Vec<_>>().join(",");
    out.push_str("\r\n");
    out
}

/// A parsed JSON value as `DictWriter` writes it: `None` as nothing,
/// everything else as Python's `str()` (`True`, lists and dicts as `repr`).
///
/// ```
/// use platform::csv_export::cell;
/// use serde_json::json;
/// assert_eq!(cell(&json!(null)), "");
/// assert_eq!(cell(&json!(false)), "False");
/// assert_eq!(cell(&json!(["x", null])), "['x', None]");
/// ```
pub fn cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        other => crate::py::to_str(other),
    }
}

/// Rows per export page.
pub const PAGE_ROWS: usize = 500;

/// Keyset paging for an export: each page is the next [`PAGE_ROWS`] rows
/// after the last key sent, in key order, so a page costs the same however
/// deep the export is and rows written meanwhile never repeat a row.
#[derive(Debug, Clone)]
pub struct Keyset {
    filter: Where,
    key: &'static str,
    after: Option<String>,
    done: bool,
}

impl Keyset {
    /// Pages of the rows `filter` keeps, keyed by the unique column `key`
    /// (a name from code, never from a request).
    pub const fn new(filter: Where, key: &'static str) -> Self {
        Self { filter, key, after: None, done: false }
    }

    /// The next page's condition and its `ORDER BY ... LIMIT` tail, or `None`
    /// once a short page was seen.
    ///
    /// ```
    /// use platform::csv_export::Keyset;
    /// use platform::sql::{Arg, Where};
    /// let mut w = Where::default();
    /// w.and("u.active = 1", []);
    /// let mut k = Keyset::new(w, "u.id");
    /// let (first, tail) = k.page().unwrap();
    /// assert_eq!((first.sql(), tail.as_str()), ("u.active = 1".to_owned(), " ORDER BY u.id LIMIT 500"));
    /// k.advance(Some("b".into()), 500);
    /// let (next, _) = k.page().unwrap();
    /// assert_eq!(next.sql(), "u.active = 1 AND u.id > ?");
    /// assert_eq!(next.args(), &[Arg::Str("b".into())]);
    /// k.advance(Some("c".into()), 3);
    /// assert!(k.page().is_none());
    /// ```
    pub fn page(&self) -> Option<(Where, String)> {
        if self.done {
            return None;
        }
        let mut w = self.filter.clone();
        if let Some(after) = &self.after {
            w.and(format!("{} > ?", self.key), [Arg::Str(after.clone())]);
        }
        Some((w, format!(" ORDER BY {} LIMIT {PAGE_ROWS}", self.key)))
    }

    /// Records a page read: the key of its last row and how many rows it
    /// had. A page shorter than [`PAGE_ROWS`] is the last.
    pub fn advance(&mut self, last: Option<String>, rows: usize) {
        self.done = rows < PAGE_ROWS;
        if last.is_some() {
            self.after = last;
        }
    }
}

/// The gzip-encoded CSV of `header` and every page of `pages`, sent as
/// `name.csv` while it is written.
pub fn download(name: &str, header: &[&str], pages: impl Pages) -> Response {
    let header: Vec<String> = header.iter().map(|h| (*h).to_owned()).collect();
    let (tx, rx) = tokio::sync::mpsc::channel::<Bytes>(4);
    tokio::spawn(write(header, pages, tx));
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk| (Ok::<_, std::convert::Infallible>(chunk), rx))
    }));
    let disposition = format!("attachment; filename=\"{name}.csv\"");
    (
        [
            (CONTENT_TYPE, "text/csv".to_owned()),
            (CONTENT_DISPOSITION, disposition),
            (CONTENT_ENCODING, "gzip".to_owned()),
        ],
        body,
    )
        .into_response()
}

/// Compresses the rows into `tx`, a page at a time. A failed page ends the
/// file early (the client sees a cut download) and is logged.
async fn write(header: Vec<String>, mut pages: impl Pages, tx: tokio::sync::mpsc::Sender<Bytes>) {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    let mut started = false;
    loop {
        let page = match pages.next().await {
            Ok(Some(page)) => page,
            Ok(None) => break,
            Err(e) => {
                tracing::error!(error = ?e, "csv export failed");
                return;
            }
        };
        let mut text = String::new();
        if !started && !page.is_empty() {
            text.push_str(&line(&header));
            started = true;
        }
        for row in &page {
            text.push_str(&line(row));
        }
        if gz.write_all(text.as_bytes()).and_then(|()| gz.flush()).is_err() {
            return;
        }
        let chunk = std::mem::take(gz.get_mut());
        if !chunk.is_empty() && tx.send(Bytes::from(chunk)).await.is_err() {
            return;
        }
    }
    if let Ok(rest) = gz.finish()
        && !rest.is_empty()
    {
        let _ = tx.send(Bytes::from(rest)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use std::io::Read;

    struct Two(u8);

    impl Pages for Two {
        fn next(&mut self) -> impl Future<Output = sqlx::Result<Option<Page>>> + Send {
            self.0 += 1;
            let page = match self.0 {
                1 => Some(vec![vec!["1".into(), "a,b".into()]]),
                2 => Some(vec![vec!["2".into(), String::new()]]),
                _ => None,
            };
            std::future::ready(Ok(page))
        }
    }

    struct Empty;

    impl Pages for Empty {
        fn next(&mut self) -> impl Future<Output = sqlx::Result<Option<Page>>> + Send {
            std::future::ready(Ok(None))
        }
    }

    async fn unzip(res: Response) -> (Response, String) {
        let (parts, body) = res.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        let mut text = String::new();
        flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut text).unwrap();
        (Response::from_parts(parts, Body::empty()), text)
    }

    #[tokio::test]
    async fn pages_become_one_gzip_file() {
        let (res, text) = unzip(download("User", &["id", "name"], Two(0))).await;
        assert_eq!(text, "id,name\r\n1,\"a,b\"\r\n2,\r\n");
        let h = res.headers();
        assert_eq!(h[CONTENT_TYPE], "text/csv");
        assert_eq!(h[CONTENT_ENCODING], "gzip");
        assert_eq!(h[CONTENT_DISPOSITION], "attachment; filename=\"User.csv\"");
    }

    #[tokio::test]
    async fn ready_rows_are_one_page() {
        let (_, text) = unzip(download("T", &["a"], Ready(Some(vec![vec!["1".into()], vec!["2".into()]])))).await;
        assert_eq!(text, "a\r\n1\r\n2\r\n");
        let (_, text) = unzip(download("T", &["a"], Ready(Some(Vec::new())))).await;
        assert_eq!(text, "", "no rows, no header");
    }

    #[tokio::test]
    async fn no_rows_is_an_empty_file() {
        let (_, text) = unzip(download("User", &["id"], Empty)).await;
        assert_eq!(text, "");
    }
}
