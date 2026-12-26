//! Files under the media root, served at `/muback-media/` (Django
//! `django.views.static.serve` behind `utils/media_serving.py`
//! `serve_media`; W5-MDA-1).
//!
//! The type comes from the file name; every answer carries `nosniff` and,
//! except PDFs, a sandboxing policy; anything but an image or a PDF is a
//! download. `If-Modified-Since` gets `304` when the file is not newer.
//! The requested path must name a file inside the root: anything else is
//! the same `404` as a missing file. A small file is read whole, a larger
//! one streamed.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::header::{
    CONTENT_DISPOSITION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE, LAST_MODIFIED,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::{Bytes, BytesMut};
use chrono::{DateTime, NaiveDateTime, Utc};
use std::io::Read as _;
use tokio::io::AsyncReadExt as _;

use super::MediaStore;
use super::mime::guess_type;
use crate::envelope::ApiError;

/// The policy of every answer but a PDF's.
pub const SANDBOX_CSP: &str = "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'; sandbox";

/// Types shown inline; everything else is a download.
pub const INLINE_TYPES: [&str; 9] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/avif",
    "image/svg+xml",
    "image/x-icon",
    "image/vnd.microsoft.icon",
    "application/pdf",
];

/// Files up to this size (covers, pictures) are read whole, in one trip to
/// the blocking pool, and sent as one piece; larger ones are streamed, so
/// a download holds at most this much memory. Django's gunicorn hands a
/// file to the kernel (`sendfile`), which a safe hyper body cannot: a 1 MiB
/// PDF costs about the same CPU on both and is slower here (performance
/// README, wave 5).
const WHOLE: u64 = 256 * 1024;

/// The piece a streamed file is read in.
const CHUNK: u64 = 64 * 1024;

/// The relative path `path` names under the root, or `None` when it is
/// empty, absolute, holds a NUL, a backslash or a `..` part. Empty and `.`
/// parts are dropped, as `posixpath.normpath` drops them.
///
/// ```
/// use platform::media::relative_path;
/// assert_eq!(relative_path("user//cover/./a.png").unwrap().to_str(), Some("user/cover/a.png"));
/// assert!(relative_path("../x").is_none() && relative_path("/etc/x").is_none() && relative_path("a/..").is_none());
/// assert!(relative_path("").is_none() && relative_path("a\0b").is_none() && relative_path("./").is_none());
/// ```
pub fn relative_path(path: &str) -> Option<PathBuf> {
    if path.starts_with('/') || path.contains(['\0', '\\']) {
        return None;
    }
    let mut out = PathBuf::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            name => out.push(name),
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// `Content-Disposition` as Django's `FileResponse` writes it for `name`.
///
/// ```
/// use platform::media::inline_disposition;
/// assert_eq!(inline_disposition("a \"b\".png"), r#"inline; filename="a \"b\".png""#);
/// assert_eq!(inline_disposition("é.png"), "inline; filename*=utf-8''%C3%A9.png");
/// ```
pub fn inline_disposition(name: &str) -> String {
    if name.is_ascii() {
        format!("inline; filename=\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        let quoted: String = name
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' | b'/' => char::from(b).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        format!("inline; filename*=utf-8''{quoted}")
    }
}

/// An HTTP date (`Last-Modified`) for `unix` seconds.
///
/// ```
/// assert_eq!(platform::media::http_date(784_111_777), "Sun, 06 Nov 1994 08:49:37 GMT");
/// ```
pub fn http_date(unix: i64) -> String {
    DateTime::<Utc>::from_timestamp(unix, 0).unwrap_or_default().format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// Unix seconds of an HTTP date in any of its three forms (Django
/// `parse_http_date`).
///
/// ```
/// use platform::media::parse_http_date;
/// assert_eq!(parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
/// assert_eq!(parse_http_date("Sunday, 06-Nov-94 08:49:37 GMT"), Some(784_111_777));
/// assert_eq!(parse_http_date("Sun Nov  6 08:49:37 1994"), Some(784_111_777));
/// assert_eq!(parse_http_date("yesterday"), None);
/// ```
pub fn parse_http_date(text: &str) -> Option<i64> {
    ["%a, %d %b %Y %H:%M:%S GMT", "%A, %d-%b-%y %H:%M:%S GMT", "%a %b %e %H:%M:%S %Y"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(text.trim(), f).ok())
        .map(|t| t.and_utc().timestamp())
}

/// The protecting headers of `utils/media_serving.py` for type `kind` and
/// `encoding`; `disposition` is the one Django's `FileResponse` set, if any.
fn protect(response: &mut Response, kind: &str, encoding: Option<&str>, disposition: Option<&str>) {
    let headers = response.headers_mut();
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if kind != "application/pdf" {
        headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(SANDBOX_CSP));
    }
    if !INLINE_TYPES.contains(&kind) || encoding.is_some() {
        let file = disposition.and_then(|d| d.split_once(';')).map(|(_, f)| f.trim()).filter(|f| !f.is_empty());
        let value = file.map_or_else(|| "attachment".to_owned(), |f| format!("attachment; {f}"));
        if let Ok(v) = HeaderValue::from_str(&value) {
            headers.insert(CONTENT_DISPOSITION, v);
        }
    } else if let Some(v) = disposition.and_then(|d| HeaderValue::from_str(d).ok()) {
        headers.insert(CONTENT_DISPOSITION, v);
    }
}

/// The file `rel` names under `root`, resolved through links, when it is a
/// file still inside the root.
async fn inside(root: &Path, rel: &Path) -> Option<(PathBuf, std::fs::Metadata)> {
    let root = tokio::fs::canonicalize(root).await.ok()?;
    let full = tokio::fs::canonicalize(root.join(rel)).await.ok()?;
    let meta = tokio::fs::metadata(&full).await.ok()?;
    (full.starts_with(&root) && meta.is_file()).then_some((full, meta))
}

/// The first `len` bytes of the file at `full` (its size when it was looked
/// up), or fewer when it shrank since, read in one trip to the blocking
/// pool.
async fn whole(full: PathBuf, len: u64) -> io::Result<Bytes> {
    tokio::task::spawn_blocking(move || {
        let mut out = Vec::with_capacity(usize::try_from(len).map_err(io::Error::other)?);
        std::fs::File::open(&full)?.take(len).read_to_end(&mut out)?;
        Ok(Bytes::from(out))
    })
    .await
    .map_err(io::Error::other)?
}

/// The first `len` bytes of `file` (its size when it was looked up), read
/// up to [`CHUNK`] at a time. A file that grew since is not sent past the
/// `Content-Length` already promised; the stream ends early at the file's
/// end or after an error.
fn stream(file: tokio::fs::File, len: u64) -> Body {
    Body::from_stream(futures_util::stream::unfold(Some((file, len)), |state| async move {
        let (mut file, left) = state?;
        if left == 0 {
            return None;
        }
        let mut buf = BytesMut::with_capacity(left.min(CHUNK) as usize);
        match (&mut file).take(left.min(CHUNK)).read_buf(&mut buf).await {
            Ok(0) => None,
            Ok(n) => Some((Ok::<_, io::Error>(buf.freeze()), Some((file, left - n as u64)))),
            Err(e) => Some((Err(e), None)),
        }
    }))
}

impl MediaStore {
    /// The answer to `GET /muback-media/<path>` with the request's
    /// `If-Modified-Since`. The type, the policy and the file name come from
    /// the requested name, as Django's (and this `304`'s): a link inside the
    /// root is served under its own name, not its target's.
    pub async fn serve(&self, path: &str, if_modified_since: Option<&str>) -> Response {
        let Some(rel) = relative_path(path) else { return ApiError::NotFound.into_response() };
        let Some((full, meta)) = inside(&self.root, &rel).await else { return ApiError::NotFound.into_response() };
        let mtime = meta.modified().map_or(0, unix_seconds);
        if if_modified_since.and_then(parse_http_date).is_some_and(|since| mtime <= since) {
            let (kind, encoding) = guess_type(path);
            let mut response = StatusCode::NOT_MODIFIED.into_response();
            protect(&mut response, kind.unwrap_or("application/octet-stream"), encoding, None);
            return response;
        }
        let body = if meta.len() <= WHOLE {
            let Ok(bytes) = whole(full, meta.len()).await else { return ApiError::NotFound.into_response() };
            Body::from(bytes)
        } else {
            let Ok(file) = tokio::fs::File::open(&full).await else { return ApiError::NotFound.into_response() };
            stream(file, meta.len())
        };
        let (kind, encoding) = guess_type(&rel.to_string_lossy());
        let kind = kind.unwrap_or("application/octet-stream");
        let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut response = body.into_response();
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
        headers.insert(CONTENT_LENGTH, HeaderValue::from(meta.len()));
        if let Ok(v) = HeaderValue::from_str(&http_date(mtime)) {
            headers.insert(LAST_MODIFIED, v);
        }
        if let Some(e) = encoding {
            headers.insert(CONTENT_ENCODING, HeaderValue::from_static(e));
        }
        protect(&mut response, kind, encoding, Some(&inline_disposition(&name)));
        response
    }
}

/// Whole seconds since the epoch of `t` (0 before it).
fn unix_seconds(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
#[path = "serve_tests.rs"]
mod tests;
