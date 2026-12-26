//! The media worker in tests: a throwaway grant key made per run, the five
//! `MEDIA_*` settings every test app gets (so the env file's own values
//! never apply), and a fake worker on 127.0.0.1 that checks grants as the
//! real one does and reports uploads to the test app.

use std::sync::{Arc, Mutex, OnceLock};

use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::put;
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use platform::config::Secret;
use platform::media_attach::Purpose;
use platform::media_grants::{Verified, new_media_id, new_storage_key, new_upload_id, verify};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use tower::ServiceExt as _;

use crate::common::{Fixture, drop_account};

/// The `kid` of every test grant.
pub const KEY_ID: &str = "test-media-key";
/// The `X-Media-Service-Key` every test app accepts.
pub const SERVICE_KEY: &str = "test-media-service-key";
/// The worker every test app names unless a test starts a fake: a dead port.
pub const DEAD_WORKER: &str = "http://127.0.0.1:9";
/// The five settings, all empty: the worker off.
pub const OFF: [(&str, &str); 5] = [
    ("MEDIA_GRANT_PRIVATE_KEY", ""),
    ("MEDIA_GRANT_KEY_ID", ""),
    ("MEDIA_WORKER_URL", ""),
    ("MEDIA_PUBLIC_BASE_URL", ""),
    ("MEDIA_SERVICE_SECRET", ""),
];

/// The run's grant key: PEM private key and public point.
fn key() -> &'static (String, Vec<u8>) {
    static KEY: OnceLock<(String, Vec<u8>)> = OnceLock::new();
    KEY.get_or_init(|| {
        let pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap();
        let der = pair.to_pkcs8v1().unwrap();
        let pem =
            format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", STANDARD.encode(der.as_ref()));
        (pem, pair.public_key().as_ref().to_vec())
    })
}

/// The settings every test app starts with: the worker on, at [`DEAD_WORKER`].
pub fn settings() -> [(&'static str, String); 5] {
    [
        ("MEDIA_GRANT_PRIVATE_KEY", key().0.clone()),
        ("MEDIA_GRANT_KEY_ID", KEY_ID.to_owned()),
        ("MEDIA_WORKER_URL", DEAD_WORKER.to_owned()),
        ("MEDIA_PUBLIC_BASE_URL", "http://img.test/".to_owned()),
        ("MEDIA_SERVICE_SECRET", SERVICE_KEY.to_owned()),
    ]
}

/// The grant in `token` as the worker reads it now.
pub fn read_grant(token: &str) -> Option<Verified> {
    verify(token, KEY_ID, &key().1, &Secret::new(SERVICE_KEY), chrono::Utc::now().timestamp())
}

/// One upload the fake took.
#[derive(Debug, Clone)]
pub struct Put {
    /// The grant.
    pub grant: Verified,
    /// The type the sender named.
    pub content_type: String,
    /// The bytes.
    pub bytes: Bytes,
}

/// The running fake worker.
#[derive(Clone)]
pub struct FakeWorker {
    /// Its origin.
    pub url: String,
    /// What it took, oldest first.
    pub puts: Arc<Mutex<Vec<Put>>>,
    /// When set, every upload is refused with this status.
    pub refuse: Arc<Mutex<Option<StatusCode>>>,
    app: Arc<OnceLock<Router>>,
}

/// The worker's answer: a JSON `{error, code}` with `status`.
fn fail(status: StatusCode, code: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error": code, "code": code})))
}

async fn upload(
    State(f): State<FakeWorker>,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> (StatusCode, Json<Value>) {
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    let Some(grant) = bearer.and_then(read_grant) else { return fail(StatusCode::UNAUTHORIZED, "unauthorized") };
    if grant.jti != id {
        return fail(StatusCode::FORBIDDEN, "wrong_upload");
    }
    if bytes.len() as u64 > grant.max_bytes {
        return fail(StatusCode::PAYLOAD_TOO_LARGE, "too_large");
    }
    if platform::media::worker_image_type(&bytes).is_none() {
        return fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_type");
    }
    if let Some(status) = *f.refuse.lock().unwrap() {
        return fail(status, "refused");
    }
    let content_type = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    f.puts.lock().unwrap().push(Put { grant: grant.clone(), content_type, bytes: bytes.clone() });
    let report = json!({"media_id": grant.media_id, "storage_key": grant.storage_key, "mime_type": "image/webp",
                        "size_bytes": bytes.len(), "width": 120, "height": 40, "etag": "etag-1"});
    let req = Request::post(format!("/api/v1/media/internal/uploads/{id}/complete/"))
        .header("content-type", "application/json")
        .header("x-media-service-key", SERVICE_KEY)
        .body(Body::from(report.to_string()))
        .unwrap();
    let app = f.app.get().expect("attach the app first").clone();
    let done = app.oneshot(req).await.unwrap().status();
    if done.is_client_error() {
        return fail(StatusCode::CONFLICT, "upload_not_accepted");
    }
    if !done.is_success() {
        return fail(StatusCode::BAD_GATEWAY, "backend_unavailable");
    }
    let url = format!("http://img.test/v1/media/{}", grant.media_id);
    (StatusCode::OK, Json(json!({"media_id": grant.media_id, "url": url, "width": 120, "height": 40})))
}

impl FakeWorker {
    /// Starts a fake on an ephemeral local port.
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            puts: Arc::default(),
            refuse: Arc::default(),
            app: Arc::new(OnceLock::new()),
        };
        let app = Router::new().route("/v1/uploads/{id}", put(upload)).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }

    /// Hands the fake the app it reports uploads to.
    pub fn attach(&self, app: Router) {
        self.app.set(app).ok();
    }

    /// The uploads taken so far.
    pub fn taken(&self) -> Vec<Put> {
        self.puts.lock().unwrap().clone()
    }
}

/// Removes the media rows `user` made, their attachments first, then the
/// account.
pub async fn drop_with_media(pool: &MySqlPool, user: &Fixture) {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM media_asset WHERE created_by = ?")
        .bind(&user.id)
        .fetch_all(pool)
        .await
        .unwrap();
    if !ids.is_empty() {
        platform::sql::query_in("DELETE FROM media_attachment WHERE media_id IN ({ids})", &[], &ids)
            .execute(pool)
            .await
            .unwrap();
        platform::sql::query_in("DELETE FROM media_asset WHERE id IN ({ids})", &[], &ids).execute(pool).await.unwrap();
    }
    drop_account(pool, user).await;
}

/// The status of media row `id`.
pub async fn status(pool: &MySqlPool, id: &str) -> String {
    sqlx::query_scalar("SELECT CAST(status AS CHAR) FROM media_asset WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// A media row of `user` for `purpose` in `status`, expiring `expires_in`
/// seconds from now (never for `None`): its media id, upload id and key.
pub async fn asset(
    pool: &MySqlPool,
    user: &Fixture,
    purpose: &Purpose,
    status: &str,
    expires_in: Option<i64>,
) -> (String, String, String) {
    let (id, upload, key) = (new_media_id(), new_upload_id(), new_storage_key(purpose.folder));
    let expires = expires_in.map(|s| chrono::Utc::now().naive_utc() + chrono::Duration::seconds(s));
    sqlx::query(
        "INSERT INTO media_asset (id, upload_id, owner_id, created_by, updated_by, purpose, storage_key, status,
                                  visibility, mime_type, expires_at, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'PUBLIC', 'image/webp', ?, UTC_TIMESTAMP(6), UTC_TIMESTAMP(6))",
    )
    .bind(&id)
    .bind(&upload)
    .bind(&user.id)
    .bind(&user.id)
    .bind(&user.id)
    .bind(purpose.name)
    .bind(&key)
    .bind(status)
    .bind(expires)
    .execute(pool)
    .await
    .unwrap();
    (id, upload, key)
}
