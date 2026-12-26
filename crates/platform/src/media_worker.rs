//! The media worker (ADR 0015): signed grants for new uploads (Django
//! `utils/media_service.py`: `_check_file`, `create_uploads`) and the one
//! upload the API sends itself, a profile cover.
//!
//! An upload starts as a `PENDING` row with a signed grant; the worker
//! stores the image and reports it (`READY`); a record then attaches it
//! ([`crate::media_attach::set`]). A grant is signed inside the transaction
//! that writes its row, so a failure leaves neither. An asset nothing uses
//! any more ends as `DELETING`, and the worker's cleanup job has the media
//! worker delete its object ([`MediaWorker::batch_delete`]).

use std::collections::HashSet;
use std::time::Duration;

use bytes::Bytes;
use chrono::TimeDelta;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::config::{MediaSettings, Secret};
use crate::envelope::ApiError;
use crate::media_attach::Purpose;
use crate::media_grants::{GRANT_TTL_SECONDS, Signer, Upload, new_media_id, new_storage_key, new_upload_id};
use crate::sql::{Arg, repeat_row};
use crate::time::now_micros;

/// How long a `PENDING` upload may wait for the worker.
pub const PENDING_TTL: TimeDelta = TimeDelta::minutes(15);
/// How long a `READY` upload may wait for a record to attach it.
pub const READY_TTL: TimeDelta = TimeDelta::hours(24);
/// Unfinished uploads (unexpired `PENDING` or `READY`) one user may hold
/// (W5-MDA-5).
pub const MAX_OPEN_UPLOADS_PER_USER: i64 = 20;
/// Content types a client may announce.
pub const ALLOWED_CONTENT_TYPES: [&str; 3] = ["image/jpeg", "image/png", "image/webp"];
/// The refusal past [`MAX_OPEN_UPLOADS_PER_USER`].
pub const TOO_MANY: &str = "Too many unfinished uploads. Please wait a few minutes and try again";
/// Keys one batch delete may name (the media worker takes up to 100).
pub const BATCH_DELETE_MAX: usize = 100;
/// How long one batch delete may take (Django `WORKER_TIMEOUT_SECONDS`).
pub const BATCH_DELETE_TIMEOUT: Duration = Duration::from_secs(30);

/// What a client gets for one upload, in Django's key order.
#[derive(Serialize)]
pub struct UploadGrant {
    /// The media row.
    pub media_id: String,
    /// The upload id.
    pub upload_id: String,
    /// Where the client sends the bytes.
    pub upload_url: String,
    /// The signed grant, sent as `Authorization: Bearer`.
    pub upload_token: String,
    /// Seconds the grant is valid.
    pub expires_in: i64,
    /// The largest file the worker takes.
    pub max_bytes: u64,
}

/// Why the worker did not take a file the API sent.
#[derive(Debug, thiserror::Error)]
pub enum PutError {
    /// The worker answered with this status.
    #[error("the media worker answered {0}")]
    Refused(u16),
    /// No answer.
    #[error("the media worker could not be reached")]
    Unreachable(#[source] reqwest::Error),
}

/// Why a batch delete removed nothing.
#[derive(Debug, thiserror::Error)]
pub enum DeleteError {
    /// The worker answered with this status, not 200.
    #[error("the media worker answered HTTP {0}")]
    Refused(u16),
    /// The answer is not a JSON object with a list of strings `deleted`.
    #[error("the media worker's answer has no valid 'deleted' list")]
    BadAnswer,
    /// No answer.
    #[error("the media worker could not be reached")]
    Unreachable(#[source] reqwest::Error),
}

/// The keys among `sent` that `answer` reports deleted (Django
/// `_ask_worker_to_delete`): only an object whose `deleted` is a list of
/// strings counts, and a key nobody asked about is ignored.
///
/// ```
/// use platform::media_worker::handled;
/// let sent = ["a".to_owned(), "b".to_owned()];
/// let got = handled(br#"{"deleted": ["b", "x"]}"#, &sent).unwrap();
/// assert_eq!(got.into_iter().collect::<Vec<_>>(), ["b"]);
/// assert!(handled(br#"{"deleted": ["a", 1]}"#, &sent).is_none());
/// assert!(handled(br#"["a"]"#, &sent).is_none() && handled(b"{}", &sent).is_none());
/// ```
pub fn handled(answer: &[u8], sent: &[String]) -> Option<HashSet<String>> {
    let Ok(Value::Object(body)) = serde_json::from_slice(answer) else { return None };
    let deleted: HashSet<&str> = body.get("deleted")?.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
    Some(sent.iter().filter(|k| deleted.contains(k.as_str())).cloned().collect())
}

/// The files `files` a client means to upload for `purpose`, checked in
/// Django's order before anything is written: a non-empty list, the
/// purpose's count, then each file's type and size. The count on success.
///
/// ```
/// use platform::media_attach::IG_COVER;
/// use platform::media_worker::check_files;
/// use serde_json::json;
/// let ok = json!([{"content_type": "image/png", "size_bytes": 10}]);
/// assert_eq!(check_files(&IG_COVER, Some(&ok)), Ok(1));
/// assert_eq!(check_files(&IG_COVER, Some(&json!([]))), Err("At least one file is required".into()));
/// ```
pub fn check_files(purpose: &Purpose, files: Option<&Value>) -> Result<usize, String> {
    let files = files.and_then(Value::as_array).filter(|f| !f.is_empty()).ok_or("At least one file is required")?;
    if files.len() > purpose.max_count {
        return Err(format!("At most {} image(s) allowed for {}", purpose.max_count, purpose.name));
    }
    for (n, file) in (1..).zip(files) {
        check_file(purpose, file, n)?;
    }
    Ok(files.len())
}

/// Django `_check_file` for file number `n` (from 1).
fn check_file(purpose: &Purpose, file: &Value, n: usize) -> Result<(), String> {
    let Some(file) = file.as_object() else {
        return Err(format!("File {n}: expected an object with content_type and size_bytes"));
    };
    let kind = file.get("content_type").and_then(Value::as_str);
    if !kind.is_some_and(|k| ALLOWED_CONTENT_TYPES.contains(&k)) {
        return Err(format!("File {n}: only JPEG, PNG or WebP images are allowed"));
    }
    let Some(size) = file.get("size_bytes").and_then(Value::as_u64).filter(|s| *s > 0) else {
        return Err(format!("File {n}: size_bytes must be a positive whole number"));
    };
    if size > purpose.max_bytes {
        let mb = (purpose.max_bytes as f64 / 1024.0 / 1024.0 * 10.0).round() / 10.0;
        return Err(format!("File {n}: larger than {} MB", crate::py::float_repr(mb)));
    }
    Ok(())
}

/// The API's link to the media worker.
pub struct MediaWorker {
    signer: Signer,
    service_secret: Secret,
    worker_url: String,
    http: reqwest::Client,
}

impl std::fmt::Debug for MediaWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaWorker").field("worker_url", &self.worker_url).finish_non_exhaustive()
    }
}

impl MediaWorker {
    /// The worker of `settings`. Its client follows no redirect and gives
    /// up after 25 s, inside the API's request deadline.
    ///
    /// # Errors
    /// The grant key is not a P-256 private key, or the client cannot be built.
    pub fn new(settings: &MediaSettings) -> anyhow::Result<Self> {
        let secret = settings.service_secret.clone();
        let signer = Signer::new(settings.grant_private_key.expose(), &settings.grant_key_id, secret.clone())
            .map_err(anyhow::Error::msg)?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(25))
            .build()?;
        Ok(Self {
            signer,
            service_secret: secret,
            worker_url: settings.worker_url.trim_end_matches('/').to_owned(),
            http,
        })
    }

    /// The public key grants are signed with (tests' fake worker).
    pub fn public_key(&self) -> &[u8] {
        self.signer.public_key()
    }

    /// Where the bytes of `upload_id` go.
    pub fn upload_url(&self, upload_id: &str) -> String {
        format!("{}/v1/uploads/{upload_id}", self.worker_url)
    }

    /// Whether `given` (`X-Media-Service-Key`) is the service secret,
    /// compared in constant time. An empty secret refuses everyone.
    pub fn service_key_ok(&self, given: Option<&str>) -> bool {
        !self.service_secret.expose().is_empty() && self.service_secret.matches(given.unwrap_or(""))
    }

    /// `count` new `PENDING` uploads of `owner_id` for `purpose`, each with
    /// its grant, all or none. The owner's row is locked first, so two
    /// requests cannot both pass the quota.
    ///
    /// # Errors
    /// `400` when the owner is gone or over [`MAX_OPEN_UPLOADS_PER_USER`].
    pub async fn create_uploads(
        &self,
        pool: &MySqlPool,
        purpose: &Purpose,
        owner_id: &str,
        count: usize,
    ) -> Result<Vec<UploadGrant>, ApiError> {
        let now = now_micros();
        let mut tx = pool.begin().await?;
        if !crate::db::lock_user(&mut tx, owner_id).await?.is_active() {
            return Err(ApiError::bad(crate::db::NO_USER));
        }
        let open: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM media_asset
             WHERE owner_id = ? AND status IN ('PENDING', 'READY') AND expires_at > ?",
        )
        .bind(owner_id)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        if open + count as i64 > MAX_OPEN_UPLOADS_PER_USER {
            return Err(ApiError::bad(TOO_MANY));
        }
        let issued = now.and_utc().timestamp();
        let mut grants = Vec::with_capacity(count);
        let mut args = Vec::with_capacity(count * 10);
        for _ in 0..count {
            let (media_id, upload_id, key) = (new_media_id(), new_upload_id(), new_storage_key(purpose.folder));
            let upload = Upload {
                owner_id,
                upload_id: &upload_id,
                media_id: &media_id,
                storage_key: &key,
                purpose: purpose.name,
                max_bytes: purpose.max_bytes,
                max_dim: purpose.max_dimension,
            };
            let token = self.signer.grant(&upload, issued);
            let owner = || Arg::Str(owner_id.to_owned());
            args.extend([Arg::Str(media_id.clone()), Arg::Str(upload_id.clone()), owner(), owner(), owner()]);
            args.extend([Arg::Str(purpose.name.to_owned()), Arg::Str(key), Arg::Time(now + PENDING_TTL)]);
            args.extend([Arg::Time(now), Arg::Time(now)]);
            let upload_url = self.upload_url(&upload_id);
            grants.push(UploadGrant {
                media_id,
                upload_id,
                upload_url,
                upload_token: token,
                expires_in: GRANT_TTL_SECONDS,
                max_bytes: purpose.max_bytes,
            });
        }
        let sql = format!(
            "INSERT INTO media_asset (id, upload_id, owner_id, created_by, updated_by, purpose, storage_key,
                                      status, visibility, expires_at, created_at, updated_at)
             VALUES {}",
            repeat_row("(?, ?, ?, ?, ?, ?, ?, 'PENDING', 'PUBLIC', ?, ?, ?)", count)
        );
        crate::sql::execute(&mut tx, sql, args).await?;
        tx.commit().await?;
        Ok(grants)
    }

    /// Asks the worker to delete the objects `keys` (at most
    /// [`BATCH_DELETE_MAX`]) and drop its cached copies of `media_ids`:
    /// `POST /internal/media/batch-delete` with the service key, no
    /// redirect, [`BATCH_DELETE_TIMEOUT`]. The keys it reports handled
    /// ([`handled`]).
    ///
    /// # Errors
    /// No answer, an answer other than 200, or one without a valid list.
    pub async fn batch_delete(&self, keys: &[String], media_ids: &[String]) -> Result<HashSet<String>, DeleteError> {
        let sent = self
            .http
            .post(format!("{}/internal/media/batch-delete", self.worker_url))
            .timeout(BATCH_DELETE_TIMEOUT)
            .header("X-Media-Service-Key", self.service_secret.expose())
            .json(&json!({"keys": keys, "media_ids": media_ids}))
            .send()
            .await
            .map_err(DeleteError::Unreachable)?;
        let status = sent.status().as_u16();
        if status != 200 {
            return Err(DeleteError::Refused(status));
        }
        let answer = sent.bytes().await.map_err(DeleteError::Unreachable)?;
        handled(&answer, keys).ok_or(DeleteError::BadAnswer)
    }

    /// Sends `bytes` (of type `content_type`) for `grant`, as a browser
    /// would; the worker stores them and reports the upload complete before
    /// it answers.
    ///
    /// # Errors
    /// The worker refused the file or did not answer.
    pub async fn put(&self, grant: &UploadGrant, content_type: &str, bytes: Bytes) -> Result<(), PutError> {
        let sent = self
            .http
            .put(&grant.upload_url)
            .bearer_auth(&grant.upload_token)
            .header(http::header::CONTENT_TYPE, content_type)
            .body(bytes)
            .send()
            .await
            .map_err(PutError::Unreachable)?;
        match sent.status().as_u16() {
            200 => Ok(()),
            status => Err(PutError::Refused(status)),
        }
    }
}

#[cfg(test)]
#[path = "media_worker_tests.rs"]
mod tests;
