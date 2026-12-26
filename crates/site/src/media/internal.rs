//! The media worker's calls (Django `MediaUploadCompleteAPI.post`,
//! `MediaResolveAPI.get`; `utils/media_service.py` `complete_upload`,
//! `resolve_public`). Both take `X-Media-Service-Key`, compared in constant
//! time; DRF's 403 otherwise.
//!
//! `complete/` moves a `PENDING` upload to `READY` once the worker stored
//! it; a repeat for a `READY` or `ATTACHED` upload changes nothing. An
//! expired upload can no longer be completed (W5-MDA-3); a size beyond the
//! column is refused like any bad size (W5-MDA-4); a body that is not an
//! object does not match (W5-MDA-2). The worker retries a 5xx and gives up
//! on a 4xx, so every refusal is a 4xx.

use axum::extract::{Path, Request, State};
use axum::http::HeaderMap;
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::form::multipart::read_files;
use platform::media_attach::is_media_id;
use platform::media_worker::{MediaWorker, READY_TTL};
use platform::time::now_micros;
use serde_json::{Value, json};

use crate::SiteState;

/// DRF's refusal of a caller without the key.
pub const DENIED: &str = "You do not have permission to perform this action.";

/// The worker link, when the caller sent its key.
fn worker(st: &SiteState, headers: &HeaderMap) -> ApiResult<std::sync::Arc<MediaWorker>> {
    let worker = st.core.media_worker.clone().ok_or(ApiError::NotFound)?;
    let key = headers.get("x-media-service-key").and_then(|v| v.to_str().ok());
    if worker.service_key_ok(key) { Ok(worker) } else { Err(ApiError::Forbidden(DENIED.to_owned())) }
}

/// A 409 with `text`, as the worker reads it.
fn conflict(text: impl Into<String>) -> ApiError {
    ApiError::Failure { status: 409, message: Box::new(Message::general(text)), response: Box::new(json!({})) }
}

/// An upload as `complete/` reads it.
#[derive(Debug, sqlx::FromRow)]
pub struct Upload {
    /// The media id.
    pub id: String,
    /// The upload id.
    pub upload_id: String,
    /// The storage key.
    pub storage_key: String,
    /// Its status.
    pub status: String,
    /// When it expires.
    pub expires_at: Option<NaiveDateTime>,
}

/// What the worker reported, checked.
#[derive(Debug, PartialEq, Eq)]
pub struct Stored {
    /// Bytes stored.
    pub size_bytes: u32,
    /// Width, at most 65535.
    pub width: u16,
    /// Height, at most 65535.
    pub height: u16,
    /// The object's etag.
    pub etag: Option<String>,
}

/// What `complete/` does with `upload` given `body` at `now`: `None` when
/// it is already done, else the checked values; the 409 text when refused.
pub fn check(upload: &Upload, body: &Body, now: NaiveDateTime) -> Result<Option<Stored>, String> {
    let text = |k: &str| body.get(k).and_then(Value::as_str);
    if text("media_id") != Some(upload.id.as_str()) || text("storage_key") != Some(upload.storage_key.as_str()) {
        return Err("Upload details do not match".to_owned());
    }
    match upload.status.as_str() {
        "READY" | "ATTACHED" => return Ok(None),
        "PENDING" if upload.expires_at.is_none_or(|at| at > now) => {}
        status => return Err(format!("Upload can no longer be completed ({status})")),
    }
    let positive = |k: &str, max: u64| {
        body.get(k)
            .and_then(Value::as_u64)
            .filter(|n| (1..=max).contains(n))
            .ok_or_else(|| format!("'{k}' must be a positive whole number"))
    };
    let size_bytes = positive("size_bytes", u64::from(u32::MAX))? as u32;
    let width = positive("width", u64::MAX)?.min(65_535) as u16;
    let height = positive("height", u64::MAX)?.min(65_535) as u16;
    if text("mime_type") != Some("image/webp") {
        return Err("'mime_type' must be image/webp".to_owned());
    }
    let etag = match body.get("etag") {
        None | Some(Value::Null) => None,
        Some(Value::String(e)) if e.chars().count() <= 128 => Some(e.clone()),
        Some(_) => return Err("'etag' is invalid".to_owned()),
    };
    Ok(Some(Stored { size_bytes, width, height, etag }))
}

/// `POST media/internal/uploads/{upload_id}/complete/`.
///
/// # Errors
/// 403 [`DENIED`]; 404 "Unknown upload"; 409 with [`check`]'s texts.
pub async fn complete(State(st): State<SiteState>, Path(upload_id): Path<String>, req: Request) -> ApiResult<Response> {
    worker(&st, req.headers())?;
    let (body, _) = read_files(req, &[]).await?;
    let now = now_micros();
    let mut tx = st.core.pool.begin().await?;
    let found: Option<Upload> = sqlx::query_as(
        "SELECT id, upload_id, storage_key, CAST(status AS CHAR) AS status, expires_at
         FROM media_asset WHERE upload_id = ? FOR UPDATE",
    )
    .bind(&upload_id)
    .fetch_optional(&mut *tx)
    .await?;
    // The column folds case; an upload id is matched exactly.
    let Some(upload) = found.filter(|u| u.upload_id == upload_id) else {
        return Err(ApiError::NotFoundText("Unknown upload".to_owned()));
    };
    let Some(stored) = check(&upload, &body, now).map_err(conflict)? else {
        return Ok(envelope::ok(&json!({"media_id": upload.id, "status": upload.status})));
    };
    sqlx::query(
        "UPDATE media_asset SET status = 'READY', mime_type = 'image/webp', size_bytes = ?, width = ?, height = ?,
                etag = ?, expires_at = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(stored.size_bytes)
    .bind(stored.width)
    .bind(stored.height)
    .bind(&stored.etag)
    .bind(now + READY_TTL)
    .bind(now)
    .bind(&upload.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(envelope::ok(&json!({"media_id": upload.id, "status": "READY"})))
}

/// A public image as the worker reads it.
#[derive(sqlx::FromRow)]
struct Public {
    id: String,
    storage_key: String,
    status: String,
    visibility: String,
    mime_type: Option<String>,
}

/// `GET media/internal/{media_id}/resolve/`: where to read a public image.
///
/// # Errors
/// 403 [`DENIED`]; 404 "Not found" unless the image is attached and public.
pub async fn resolve(
    State(st): State<SiteState>,
    Path(media_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    worker(&st, &headers)?;
    let not_found = || ApiError::NotFoundText("Not found".to_owned());
    if !is_media_id(&media_id) {
        return Err(not_found());
    }
    let found: Option<Public> = sqlx::query_as(
        "SELECT id, storage_key, CAST(status AS CHAR) AS status, CAST(visibility AS CHAR) AS visibility, mime_type
         FROM media_asset WHERE id = ? AND status = 'ATTACHED' AND visibility = 'PUBLIC'",
    )
    .bind(&media_id)
    .fetch_optional(&st.core.pool)
    .await?;
    let a = found.filter(|a| a.id == media_id).ok_or_else(not_found)?;
    Ok(envelope::ok(&json!({
        "media_id": a.id,
        "storage_key": a.storage_key,
        "status": a.status,
        "visibility": a.visibility,
        "mime_type": a.mime_type,
    })))
}

#[cfg(test)]
#[path = "internal_tests.rs"]
mod tests;
