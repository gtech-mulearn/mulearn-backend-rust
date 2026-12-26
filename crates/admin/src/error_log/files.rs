//! `DownloadErrorLogAPI`, `ViewErrorLogAPI` and `ClearErrorLogAPI`
//! (`error_view.py`): one log file, by name, downloaded, shown or emptied.
//!
//! Only `error`, `request` and `root` are served; any other name is "<name>
//! Not Found" (W5-ERR-4). Downloads stream the file with secret values
//! masked, a line at a time; `view/` answers files up to
//! [`VIEW_CAP`](super::VIEW_CAP), masked (W5-ERR-1, W5-ERR-4). Only Admins
//! clear a file, and each clear writes an `ERROR_LOG_CLEAR` audit row
//! (W5-ERR-3); a failed clear says so (W5-ERR-9).

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read};
use std::path::PathBuf;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::permission::Permission;
use serde_json::json;
use tokio::sync::mpsc::Sender;

use super::VIEW_CAP;
use super::mask::{Masker, mask_text};
use crate::AdminState;

/// The longest piece of a line masked at once.
const LINE_CAP: u64 = 1024 * 1024;

/// How much masked text a download sends at once.
const CHUNK: usize = 64 * 1024;

/// Django's answer for a file it does not serve.
fn not_found(name: &str) -> ApiError {
    ApiError::bad(format!("{name} Not Found"))
}

/// The path of an existing log file `name`, else "<name> Not Found".
fn existing(st: &AdminState, name: &str) -> ApiResult<PathBuf> {
    st.logs.path(name).filter(|p| p.is_file()).ok_or_else(|| not_found(name))
}

/// Text as Python's text mode reads it: `\r\n` and `\r` become `\n`.
///
/// ```
/// use admin::error_log::files::universal_newlines;
/// assert_eq!(universal_newlines("a\r\nb\rc\n".to_owned()), "a\nb\nc\n");
/// ```
pub fn universal_newlines(text: String) -> String {
    if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text }
}

/// Sends the file at `path`, masked, into `tx` in chunks; a read error ends
/// the body with that error.
fn send_masked(path: &PathBuf, tx: &Sender<io::Result<Bytes>>) {
    let mut reader = match File::open(path) {
        Ok(file) => BufReader::new(file),
        Err(e) => {
            let _ = tx.blocking_send(Err(e));
            return;
        }
    };
    let mut masker = Masker::default();
    let mut chunk = String::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.by_ref().take(LINE_CAP).read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => chunk.push_str(&masker.line(&String::from_utf8_lossy(&line))),
            Err(e) => {
                let _ = tx.blocking_send(Err(e));
                return;
            }
        }
        if chunk.len() >= CHUNK && tx.blocking_send(Ok(Bytes::from(std::mem::take(&mut chunk)))).is_err() {
            return;
        }
    }
    if !chunk.is_empty() {
        let _ = tx.blocking_send(Ok(Bytes::from(chunk)));
    }
}

/// `GET error-log/{log_name}/`: the file as an attachment named
/// `<log_name>`, masked.
pub async fn download(State(st): State<AdminState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ErrorLogManage).await?;
    let path = existing(&st, &name)?;
    let (tx, rx) = tokio::sync::mpsc::channel::<io::Result<Bytes>>(4);
    tokio::task::spawn_blocking(move || send_masked(&path, &tx));
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk| (chunk, rx))
    }));
    let disposition = format!("attachment; filename=\"{name}\"");
    Ok(([(CONTENT_TYPE, "application/octet-stream".to_owned()), (CONTENT_DISPOSITION, disposition)], body)
        .into_response())
}

/// The masked text of a file of `len` bytes, or the view's refusal.
fn view_text(name: &str, bytes: Vec<u8>, len: u64) -> ApiResult<String> {
    if len > VIEW_CAP {
        return Err(ApiError::bad(format!("{name} is too large to view; download it instead.")));
    }
    let text = String::from_utf8(bytes).map_err(|_| ApiError::bad("Error reading log file"))?;
    Ok(mask_text(&universal_newlines(text)))
}

/// `GET error-log/view/{log_name}/`: the file's text, masked.
pub async fn view(State(st): State<AdminState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ErrorLogManage).await?;
    let path = existing(&st, &name)?;
    let read = tokio::task::spawn_blocking(move || -> io::Result<(Vec<u8>, u64)> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut bytes = Vec::new();
        if len <= VIEW_CAP {
            file.take(VIEW_CAP + 1).read_to_end(&mut bytes)?;
        }
        let read = bytes.len() as u64;
        Ok((bytes, len.max(read)))
    })
    .await
    .map_err(ApiError::internal)?;
    let (bytes, len) = read.map_err(|_| ApiError::bad("Error reading log file"))?;
    Ok(ok(&view_text(&name, bytes, len)?))
}

/// `POST error-log/clear/{log_name}/`: empties the file and records who did
/// it, with the size it had.
pub async fn clear(State(st): State<AdminState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ErrorLogClear).await?;
    let path = existing(&st, &name)?;
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    let mut tx = st.core.pool.begin().await?;
    let entity = format!("{name}.log");
    audit::record(
        &mut tx,
        Entry {
            action: Action::ErrorLogClear,
            actor_id: user.id(),
            subject_id: None,
            ig_id: None,
            entity_name: "error_log",
            entity_id: &entity,
            old_data: Some(json!({"size": size})),
            new_data: Some(json!({"size": 0})),
            remarks: None,
        },
    )
    .await?;
    let cleared = tokio::task::spawn_blocking(move || OpenOptions::new().write(true).open(path)?.set_len(0))
        .await
        .map_err(ApiError::internal)?;
    if cleared.is_err() {
        tx.rollback().await?;
        return Err(ApiError::bad("Could not clear the log file."));
    }
    tx.commit().await?;
    Ok(ok_message(format!("{name} log cleared successfully")))
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    #[test]
    fn the_view_refuses_large_and_undecodable_files() {
        let big = view_text("error", Vec::new(), VIEW_CAP + 1).unwrap_err();
        assert!(format!("{big:?}").contains("error is too large to view; download it instead."));
        let bad = view_text("root", vec![b'a', 0xff], 2).unwrap_err();
        assert!(format!("{bad:?}").contains("Error reading log file"));
        let text = view_text("root", b"{\"password\": \"p\"}\r\nok\n".to_vec(), 20).unwrap();
        assert_eq!(text, "{\"password\": \"********\"}\nok\n");
    }

    #[test]
    fn a_download_is_masked_across_lines_and_chunks() {
        let dir = std::env::temp_dir().join(format!("admin-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("root.log");
        let filler = "x".repeat(100);
        let mut text = String::new();
        for i in 0..1000 {
            writeln!(
                text,
                "{filler} {i}\n{{\n    \"secret\": {{\n        \"a\": \"s{i}\"\n    }},\n    \"otp\": 12\n}}"
            )
            .unwrap();
        }
        std::fs::write(&path, &text).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(10_000);
        send_masked(&path, &tx);
        drop(tx);
        let mut out = String::new();
        let mut chunks = 0;
        while let Ok(chunk) = rx.try_recv() {
            out.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
            chunks += 1;
        }
        assert!(chunks > 1);
        assert_eq!(out, mask_text(&text));
        assert!(!out.contains("\"s1\"") && !out.contains(": 12") && out.contains(&format!("{filler} 999\n")));
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        send_masked(&dir.join("missing.log"), &tx);
        assert!(rx.try_recv().unwrap().is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
