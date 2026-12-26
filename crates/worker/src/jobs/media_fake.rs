//! The fake media worker and the rows of the media cleanup tests
//! ([`super`]). Every applied run is at [`now`], in 2000, so only the tests'
//! own uploads have expired; the fake confirms only keys under [`KEYS`], so
//! nothing else is ever removed. The rows go at the start and the end of
//! every test.

use std::sync::{Arc, Mutex};

use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine as _;
use chrono::{NaiveDate, NaiveDateTime, TimeDelta};
use platform::Core;
use platform::config::{MediaSettings, Secret};
use platform::media_worker::MediaWorker;
use platform::sql::{Arg, execute, repeat_row};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::super::fixtures::{user, wipe_user};

/// The start of every storage key the tests write.
pub(super) const KEYS: &str = "wjx-media/";
/// The `target_type` of every attachment the tests write.
const TARGET: &str = "wjx-media";

pub(super) fn at(day: u32, second: i64) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2000, 1, day).unwrap().and_hms_opt(0, 0, 0).unwrap() + TimeDelta::seconds(second)
}

/// The time of every applied run.
pub(super) fn now() -> NaiveDateTime {
    at(2, 0)
}

/// Statements (SQL, the id it binds) the fake runs during its first call.
pub(super) type Meanwhile = Arc<Mutex<Option<(MySqlPool, Vec<(&'static str, String)>)>>>;

/// What the fake saw (service key, body), and how it answers.
#[derive(Clone, Default)]
pub(super) struct Fake {
    pub(super) seen: Arc<Mutex<Vec<(String, Value)>>>,
    /// Answer this status instead of 200 with the confirmed keys.
    pub(super) status: Option<u16>,
    /// Keys it reports handled although nobody asked for them.
    pub(super) extra: Vec<String>,
    /// Keys it does not handle.
    pub(super) skip: Vec<String>,
    /// Statements run during the first call: a change made meanwhile.
    pub(super) meanwhile: Meanwhile,
}

async fn delete(State(f): State<Fake>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, String) {
    let key = headers.get("x-media-service-key").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    f.seen.lock().unwrap().push((key, body.clone()));
    let meanwhile = f.meanwhile.lock().unwrap().take();
    if let Some((pool, statements)) = meanwhile {
        for (sql, id) in statements {
            sqlx::query(sql).bind(id).execute(&pool).await.unwrap();
        }
    }
    if let Some(status) = f.status {
        return (StatusCode::from_u16(status).unwrap(), r#"{"deleted": []}"#.into());
    }
    let sent = body["keys"].as_array().cloned().unwrap_or_default();
    let mut deleted: Vec<String> = sent
        .iter()
        .filter_map(Value::as_str)
        .filter(|k| k.starts_with(KEYS) && !f.skip.iter().any(|s| s == k))
        .map(str::to_owned)
        .collect();
    deleted.extend(f.extra.iter().cloned());
    (StatusCode::OK, json!({"deleted": deleted}).to_string())
}

/// `core` with a media worker at `url` and `MEDIA_CLEANUP_DRY_RUN` set to `dry`.
pub(super) fn with_worker(core: &Core, url: &str, dry: bool) -> Core {
    let der = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap().to_pkcs8v1().unwrap();
    let b64 = base64::engine::general_purpose::STANDARD.encode(der.as_ref());
    let worker = MediaWorker::new(&MediaSettings {
        grant_private_key: Secret::new(format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----")),
        grant_key_id: "wjx-k".into(),
        worker_url: url.into(),
        service_secret: Secret::new("wjx-svc"),
    })
    .unwrap();
    let mut settings = (*core.settings).clone();
    settings.media_cleanup_dry_run = dry;
    let mut core = core.clone();
    core.settings = Arc::new(settings);
    core.media_worker = Some(Arc::new(worker));
    core
}

/// Starts `fake` and points `core` at it.
pub(super) async fn serve(core: &Core, fake: &Fake, dry: bool) -> Core {
    let app = Router::new().route("/internal/media/batch-delete", post(delete)).with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    with_worker(core, &format!("http://{addr}"), dry)
}

/// One test upload: its id and storage key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Up {
    pub(super) id: String,
    pub(super) key: String,
}

fn short_id() -> String {
    format!("wjxm{}", &uuid::Uuid::new_v4().simple().to_string()[..28])
}

/// `n` uploads of `owner` in `status`, expiring at `expires`, changed at
/// `updated` plus their index in seconds, in one statement.
pub(super) async fn uploads(
    pool: &MySqlPool,
    owner: &str,
    n: usize,
    status: &str,
    expires: Option<NaiveDateTime>,
    updated: NaiveDateTime,
) -> Vec<Up> {
    let mut args = Vec::with_capacity(n * 10);
    let mut ups = Vec::with_capacity(n);
    for i in 0..n {
        let up = Up { id: short_id(), key: format!("{KEYS}{}", uuid::Uuid::new_v4()) };
        args.extend([Arg::Str(up.id.clone()), Arg::Str(short_id()), Arg::Str(owner.into())]);
        args.extend([Arg::Str(up.key.clone()), Arg::Str(status.into())]);
        args.push(expires.map_or(Arg::MaybeStr(None), Arg::Time));
        args.extend([Arg::Str(owner.into()), Arg::Str(owner.into()), Arg::Time(updated)]);
        args.push(Arg::Time(updated + TimeDelta::seconds(i as i64)));
        ups.push(up);
    }
    let sql = format!(
        "INSERT INTO media_asset (id, upload_id, owner_id, purpose, storage_key, status, expires_at, created_by,
                                  updated_by, created_at, updated_at) VALUES {}",
        repeat_row("(?, ?, ?, 'user_cover', ?, ?, ?, ?, ?, ?, ?)", n)
    );
    execute(&mut pool.acquire().await.unwrap(), sql, args).await.unwrap();
    ups
}

/// One upload.
pub(super) async fn upload(
    pool: &MySqlPool,
    owner: &str,
    status: &str,
    expires: Option<NaiveDateTime>,
    updated: NaiveDateTime,
) -> Up {
    uploads(pool, owner, 1, status, expires, updated).await.remove(0)
}

/// Attaches `up` to a test record.
pub(super) const ATTACH: &str =
    "INSERT INTO media_attachment (media_id, target_type, target_id, role) VALUES (?, 'wjx-media', 't', 'cover')";

/// `up`'s status and last change, `None` once removed.
pub(super) async fn row(pool: &MySqlPool, up: &Up) -> Option<(String, NaiveDateTime)> {
    sqlx::query_as("SELECT CAST(status AS CHAR), updated_at FROM media_asset WHERE id = ?")
        .bind(&up.id)
        .fetch_optional(pool)
        .await
        .unwrap()
}

/// How many test uploads are left.
pub(super) async fn left(pool: &MySqlPool) -> i64 {
    let like = format!("{KEYS}%");
    sqlx::query_scalar("SELECT COUNT(*) FROM media_asset WHERE storage_key LIKE ?")
        .bind(like)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Removes every test upload and attachment, and `owner` when given.
pub(super) async fn wipe(pool: &MySqlPool, owner: Option<&str>) {
    sqlx::query("DELETE FROM media_attachment WHERE target_type = ?").bind(TARGET).execute(pool).await.unwrap();
    let like = format!("{KEYS}%");
    sqlx::query("DELETE FROM media_asset WHERE storage_key LIKE ?").bind(like).execute(pool).await.unwrap();
    if let Some(owner) = owner {
        wipe_user(&mut pool.acquire().await.unwrap(), owner).await;
    }
}

/// A clean start and an owner for the test's uploads.
pub(super) async fn owner(pool: &MySqlPool) -> String {
    wipe(pool, None).await;
    user(&mut pool.acquire().await.unwrap(), "media cleanup").await
}

/// The keys of every call the fake saw.
pub(super) fn calls(fake: &Fake) -> Vec<Vec<String>> {
    let seen = fake.seen.lock().unwrap();
    seen.iter()
        .map(|(_, body)| body["keys"].as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_owned()).collect())
        .collect()
}

/// Unattached `DELETING` uploads that are not the tests'.
pub(super) async fn others(pool: &MySqlPool) -> u64 {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM media_asset a WHERE a.status = 'DELETING' AND a.storage_key NOT LIKE ?
           AND NOT EXISTS (SELECT 1 FROM media_attachment t WHERE t.media_id = a.id)",
    )
    .bind(format!("{KEYS}%"))
    .fetch_one(pool)
    .await
    .unwrap();
    n.unsigned_abs()
}
