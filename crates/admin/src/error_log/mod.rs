//! The error log viewer (Django `api/dashboard/error_log/error_view.py`,
//! `log_helper.py`): `LoggerAPI` (list, patch), `ErrorTabAPI`,
//! `ErrorGraphAPI` ([`graph`]) and the file routes `DownloadErrorLogAPI`,
//! `ViewErrorLogAPI`, `ClearErrorLogAPI` ([`files`]).
//!
//! The files live in Django's `LOGGER_DIR_PATH` (the `logger_dir` setting); only
//! `error`, `request` and `root` are served (W5-ERR-4). `error.log` is
//! parsed once per file version (its modified time and size), from its last
//! [`PARSE_CAP`] bytes, off the async threads; every answer has its secret
//! values masked (W5-ERR-1).

pub mod files;
pub mod graph;
pub mod mask;
pub mod parse;

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, ok};
use platform::permission::Permission;

use crate::AdminState;

/// The log files served, by name (`<name>.log`).
pub const NAMES: [&str; 3] = ["error", "request", "root"];

/// How much of the end of `error.log` is parsed.
pub const PARSE_CAP: u64 = 8 * 1024 * 1024;

/// The largest file `view/` answers in one string (W5-ERR-4).
pub const VIEW_CAP: u64 = 4 * 1024 * 1024;

/// Django's answer when `error.log` cannot be read.
pub const UNREADABLE: &str = "Could not read the log file.";

/// The answer when a `PATCHED` line cannot be written.
pub const UNWRITABLE: &str = "Could not write the log file.";

/// A file's version: its modified time and size, as `get_log_handler`
/// compared them.
type Version = (Option<SystemTime>, u64);

/// One parse of `error.log`.
#[derive(Debug)]
pub struct Parsed {
    /// The list answer's whole envelope.
    pub list: Bytes,
    /// What the graph reads.
    pub log: parse::Log,
}

/// The log folder and the last parse of its `error.log`.
#[derive(Debug)]
pub struct LogFiles {
    dir: Option<PathBuf>,
    cache: Mutex<Option<(Version, Arc<Parsed>)>>,
}

/// The last `cap` bytes of the file at `path`, read as Python's text mode
/// reads it (bad bytes replaced, not refused); a cut first line is dropped.
///
/// # Errors
/// The file cannot be opened or read.
pub fn read_tail(path: &FsPath, cap: u64) -> io::Result<String> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut buf = Vec::new();
    if len > cap {
        file.seek(SeekFrom::Start(len - cap))?;
        file.take(cap).read_to_end(&mut buf)?;
        let cut = buf.iter().position(|b| *b == b'\n').map_or(buf.len(), |i| i + 1);
        buf.drain(..cut);
    } else {
        file.take(cap).read_to_end(&mut buf)?;
    }
    Ok(files::universal_newlines(String::from_utf8_lossy(&buf).into_owned()))
}

impl LogFiles {
    /// The files of folder `dir` (`None`: every file is missing).
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir, cache: Mutex::new(None) }
    }

    /// The path of log `name`, when it is one of [`NAMES`] and there is a
    /// folder.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        NAMES.contains(&name).then(|| self.dir.as_ref().map(|d| d.join(format!("{name}.log")))).flatten()
    }

    /// `error.log` parsed: the cached parse while the file is unchanged.
    fn parse_now(&self) -> io::Result<Arc<Parsed>> {
        let path = self.path("error").ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let meta = std::fs::metadata(&path)?;
        let version = (meta.modified().ok(), meta.len());
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((seen, parsed)) = cache.as_ref()
            && *seen == version
        {
            return Ok(Arc::clone(parsed));
        }
        let log = parse::read(&read_tail(&path, PARSE_CAP)?);
        let list = envelope::success_bytes(&log.grouped()).map_err(io::Error::other)?;
        let parsed = Arc::new(Parsed { list, log });
        *cache = Some((version, Arc::clone(&parsed)));
        Ok(parsed)
    }

    /// `get_log_handler(error.log)`, off the async threads; 400 "Could not
    /// read the log file." when it is missing or unreadable.
    ///
    /// # Errors
    /// As above.
    pub async fn parsed(self: &Arc<Self>) -> ApiResult<Arc<Parsed>> {
        let files = Arc::clone(self);
        tokio::task::spawn_blocking(move || files.parse_now())
            .await
            .map_err(ApiError::internal)?
            .map_err(|_| ApiError::bad(UNREADABLE))
    }
}

/// An error id as the middleware makes them (a sha256 hex digest), in lower
/// case; `None` for anything else (W5-ERR-2).
///
/// ```
/// use admin::error_log::error_id;
/// let id = "AB".repeat(32);
/// assert_eq!(error_id(&id), Some("ab".repeat(32)));
/// assert_eq!(error_id(&"a".repeat(63)), None);
/// assert_eq!(error_id(&format!("{}g", "a".repeat(63))), None);
/// assert_eq!(error_id("x\n2026-12-20 10:00:00,000 ERROR"), None);
/// ```
pub fn error_id(raw: &str) -> Option<String> {
    (raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit())).then(|| raw.to_ascii_lowercase())
}

/// The line `logger.error(f"PATCHED : {id}")` wrote, at `at` (UTC, as
/// Django's `asctime`).
///
/// ```
/// use admin::error_log::patch_record;
/// let at = chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap().and_hms_micro_opt(9, 5, 7, 42_999).unwrap();
/// assert_eq!(patch_record(at, "ab"), "2026-12-20 09:05:07,042 ERROR PATCHED : ab\n");
/// ```
pub fn patch_record(at: NaiveDateTime, id: &str) -> String {
    format!("{} ERROR PATCHED : {id}\n", at.format("%Y-%m-%d %H:%M:%S,%3f"))
}

/// Appends `line` to each file, creating it.
fn append(paths: &[PathBuf], line: &str) -> io::Result<()> {
    for path in paths {
        OpenOptions::new().append(true).create(true).open(path)?.write_all(line.as_bytes())?;
    }
    Ok(())
}

/// `GET error-log/` and `tab/` (`LoggerAPI.get`, `ErrorTabAPI.get`): every
/// unpatched error id with its values.
pub async fn list(State(st): State<AdminState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ErrorLogManage).await?;
    let parsed = st.logs.parsed().await?;
    Ok(envelope::json_bytes(StatusCode::OK, parsed.list.clone()))
}

/// `PATCH error-log/patch/{error_id}/` (`LoggerAPI.patch`): marks the id's
/// entries so far as patched, in `error.log` and `root.log` as Django's
/// logger wrote it.
pub async fn patched(State(st): State<AdminState>, user: AuthUser, Path(raw): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ErrorLogManage).await?;
    let id = error_id(&raw).ok_or_else(|| ApiError::bad("Invalid error id"))?;
    let paths: Vec<PathBuf> = ["error", "root"].iter().filter_map(|n| st.logs.path(n)).collect();
    if paths.is_empty() {
        return Err(ApiError::bad(UNWRITABLE));
    }
    let line = patch_record(platform::time::now_micros(), &id);
    tokio::task::spawn_blocking(move || append(&paths, &line))
        .await
        .map_err(ApiError::internal)?
        .map_err(|_| ApiError::bad(UNWRITABLE))?;
    Ok(ok(&"Updated patch list"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_three_logs_have_a_path() {
        let files = LogFiles::new(Some(PathBuf::from("/logs")));
        assert_eq!(files.path("error"), Some(PathBuf::from("/logs/error.log")));
        assert_eq!(files.path("root"), Some(PathBuf::from("/logs/root.log")));
        assert_eq!(files.path("request"), Some(PathBuf::from("/logs/request.log")));
        for name in ["sql", "../error", "error.log", "", "Error"] {
            assert_eq!(files.path(name), None, "{name}");
        }
        assert_eq!(LogFiles::new(None).path("error"), None);
    }

    #[test]
    fn the_tail_drops_its_cut_first_line() {
        let dir = std::env::temp_dir().join(format!("admin-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.log");
        std::fs::write(&path, "first line\nsecond\nthird\n").unwrap();
        assert_eq!(read_tail(&path, 100).unwrap(), "first line\nsecond\nthird\n");
        assert_eq!(read_tail(&path, 10).unwrap(), "third\n");
        assert_eq!(read_tail(&path, 3).unwrap(), "");
        std::fs::write(&path, b"ok \xff\n").unwrap();
        assert_eq!(read_tail(&path, 100).unwrap(), "ok \u{fffd}\n");
        append(std::slice::from_ref(&path), "more\n").unwrap();
        assert!(read_tail(&path, 100).unwrap().ends_with("\nmore\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_parse_is_reused_until_the_file_changes() {
        let dir = std::env::temp_dir().join(format!("admin-parse-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = LogFiles::new(Some(dir.clone()));
        assert!(files.parse_now().is_err(), "no error.log yet");
        std::fs::write(dir.join("error.log"), "").unwrap();
        let first = files.parse_now().unwrap();
        assert!(Arc::ptr_eq(&first, &files.parse_now().unwrap()));
        append(&[dir.join("error.log")], &patch_record(platform::time::now_micros(), "ab")).unwrap();
        let second = files.parse_now().unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(second.log.patches.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
