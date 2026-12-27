//! Test harness: the real router on a local throwaway database, a fake
//! authserver and Discord webhook (`upstream`), signed tokens and fixture
//! lookups (`fixtures`), the Celery queue the app writes to (`queue`) and
//! limiter burst checks (`burst`).

mod burst;
mod fake_fcm;
mod fixtures;
mod queue;
mod roles;
mod upstream;

use std::collections::HashMap;
use std::path::PathBuf;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
pub use burst::assert_burst;
pub use fake_fcm::FakeFcm;
pub use fixtures::*;
use http_body_util::BodyExt as _;
use platform::Core;
use platform::config::Settings;
pub use queue::{BROKER, bodies, cache, queued, wait_for_body, wait_for_mail, wait_for_task};
pub use queue::{wait_for_worker_job, worker_bodies};
pub use roles::{PLAIN, creator_of, grant, reset};
use serde_json::Value;
use sqlx::MySqlPool;
use tokio::task::JoinHandle;
use tower::ServiceExt as _;
pub use upstream::{DISCORD_CLIENT, PROTECTION_KEY, Upstream};

/// The `Api-Key` every test app accepts (`BACKEND_API_KEY`).
pub const BACKEND_KEY: &str = "test-backend-key";

/// The Razorpay key id and secret every test app has: never the real account, and Razorpay is a dead port.
pub const RAZORPAY: (&str, &str) = ("rzp_test_mulearn_rs", "test-razorpay-secret");

/// What a request returned.
#[derive(Debug)]
pub struct Res {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub bytes: bytes::Bytes,
    pub json: Value,
}

impl Res {
    /// `message.general[0]`, if any.
    pub fn general(&self) -> Option<&str> {
        self.json["message"]["general"].get(0).and_then(Value::as_str)
    }

    /// The envelope's `response`.
    pub fn response(&self) -> &Value {
        &self.json["response"]
    }

    /// Asserts a 400 with this general message.
    #[track_caller]
    pub fn assert_bad(&self, text: &str) {
        assert_eq!(self.status, StatusCode::BAD_REQUEST, "{}", self.json);
        assert_eq!(self.general(), Some(text), "{}", self.json);
        assert_eq!(self.json["hasError"], true);
        assert_eq!(self.json["statusCode"], 400);
    }

    /// Asserts a 200 envelope and returns `response`.
    #[track_caller]
    pub fn ok(&self) -> &Value {
        assert_eq!(self.status, StatusCode::OK, "{}", self.json);
        assert_eq!(self.json["hasError"], false, "{}", self.json);
        assert_eq!(self.json["statusCode"], 200);
        self.response()
    }
}

/// With `MULEARN_RS_TEST_LOG` set (an `EnvFilter`, e.g. `error`), the
/// server's logs go to the test's captured output, so a failing test shows
/// what an "unhandled error" 500 was.
fn server_log() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if let Some(filter) = std::env::var_os("MULEARN_RS_TEST_LOG") {
        ONCE.call_once(|| {
            let filter = tracing_subscriber::EnvFilter::new(filter.to_string_lossy());
            let _ = tracing_subscriber::fmt().with_test_writer().with_env_filter(filter).try_init();
        });
    }
}

/// Settings and a pool, before the app starts (so tests can prepare files).
pub struct Pending {
    pub pool: MySqlPool,
    pub media: PathBuf,
    pub upstream: Upstream,
    settings: Settings,
}

/// The running app.
pub struct TestApp {
    pub app: Router,
    pub pool: MySqlPool,
    pub media: PathBuf,
    pub upstream: Upstream,
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.media);
    }
}

fn env_file() -> Option<HashMap<String, String>> {
    let path = std::env::var("MULEARN_RS_TEST_ENV_FILE").ok()?;
    let vars = dotenvy::from_path_iter(&path).unwrap_or_else(|e| panic!("reading {path}: {e}"));
    Some(vars.filter_map(Result::ok).collect())
}

impl Pending {
    /// `None` (test skipped) unless `MULEARN_RS_TEST_ENV_FILE` is set.
    pub async fn new(overrides: &[(&str, &str)]) -> Option<Self> {
        // Fixed before any test can add an account.
        run_start();
        let Some(mut vars) = env_file() else {
            eprintln!("skipped: set MULEARN_RS_TEST_ENV_FILE (and build mu_test with scripts/local_db.sh)");
            return None;
        };
        let upstream = Upstream::start().await;
        let media = std::env::temp_dir().join(format!("mulearn-rs-it-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&media).unwrap();
        let db = std::env::var("MULEARN_RS_TEST_DB").unwrap_or_else(|_| "mu_test".into());
        let set = |vars: &mut HashMap<String, String>, k: &str, v: &str| {
            vars.insert(k.to_owned(), v.to_owned());
        };
        set(&mut vars, "DATABASE_NAME", &db);
        set(&mut vars, "SECRET_KEY", SECRET);
        set(&mut vars, "BE_DOMAIN_NAME", "http://media.test");
        vars.extend(crate::media::harness::settings().map(|(k, v)| (k.to_owned(), v)));
        set(&mut vars, "AUTH_DOMAIN", &upstream.url);
        // Never the real key: the fake authserver checks for the test one.
        set(&mut vars, "PROTECTED_API_KEY", PROTECTION_KEY);
        // Never the real backend key or Firebase account: push stays
        // "configured", but a send can only reach a test's own fake FCM.
        set(&mut vars, "BACKEND_API_KEY", BACKEND_KEY);
        set(&mut vars, "FIREBASE_CREDENTIALS", "/nonexistent/mulearn-rs-test-firebase.json");
        set(&mut vars, "MULEARN_RS_FCM_BASE_URL", "http://127.0.0.1:9");
        set(&mut vars, "RAZORPAY_ID", RAZORPAY.0);
        set(&mut vars, "RAZORPAY_SECRET", RAZORPAY.1);
        set(&mut vars, "MULEARN_RS_RAZORPAY_BASE_URL", "http://127.0.0.1:9");
        set(&mut vars, "DISCORD_WEBHOOK_LINK", &format!("{}/webhook", upstream.url));
        set(&mut vars, "MULEARN_RS_GTA_RANK_URL", &format!("{}/rank", upstream.url));
        set(&mut vars, "MULEARN_RS_MEDIA_ROOT", media.to_str().unwrap());
        set(&mut vars, "MULEARN_RS_DB_MAX_CONNECTIONS", "6");
        // Every Redis the app reaches is the bench one: the env file's own
        // REDIS_HOST/PORT may name another program's Redis.
        set(&mut vars, "REDIS_HOST", "127.0.0.1");
        set(&mut vars, "REDIS_PORT", "6390");
        set(&mut vars, "MULEARN_RS_DJANGO_CACHE_REDIS", cache());
        set(&mut vars, "MULEARN_RS_CELERY_BROKER", BROKER);
        // Never the real Discord app: a test one, exchanged at the fake.
        set(&mut vars, "DISCORD_CLIENT_ID", DISCORD_CLIENT);
        set(&mut vars, "DISCORD_CLIENT_SECRET", "test-discord-secret");
        set(&mut vars, "MULEARN_RS_DISCORD_API", &format!("{}/discord", upstream.url));
        for (k, v) in overrides {
            set(&mut vars, k, v);
        }
        let settings = Settings::from_lookup(|k| vars.get(k).cloned()).unwrap();
        assert!(
            matches!(settings.db_host.as_str(), "127.0.0.1" | "localhost"),
            "integration tests only run against the local MySQL, not {}",
            settings.db_host
        );
        assert!(
            settings.db_name.starts_with("mu_test"),
            "integration tests only run on mu_test*, not {}",
            settings.db_name
        );
        let pool = platform::db::connect(&settings).await.unwrap();
        Some(Self { pool, media, upstream, settings })
    }

    /// The shared dependencies, without the routes.
    pub async fn core(&self) -> Core {
        Core::new(self.settings.clone(), self.pool.clone()).await.unwrap()
    }

    /// Builds the app (starts the leaderboard refresher).
    pub async fn start(self) -> TestApp {
        server_log();
        let core = self.core().await;
        let app = server::api(&core);
        TestApp { app, pool: self.pool, media: self.media, upstream: self.upstream }
    }
}

impl TestApp {
    /// The default test app, or `None` when DB tests are not configured.
    pub async fn start() -> Option<Self> {
        Some(Pending::new(&[]).await?.start().await)
    }

    /// Sends a request through the full middleware stack.
    pub async fn call(&self, req: Request<Body>) -> Res {
        send(self.app.clone(), req).await
    }

    /// `GET path` (under `/api/v1/`), optionally with a token.
    pub async fn get(&self, path: &str, token: Option<&str>) -> Res {
        self.call(request("GET", path, token).body(Body::empty()).unwrap()).await
    }

    /// A JSON request.
    pub async fn json(&self, method: &str, path: &str, token: Option<&str>, body: &Value) -> Res {
        self.call(json_request(method, path, token, body)).await
    }

    /// A JSON request on its own task, for a test that holds a lock meanwhile.
    pub fn spawn_json(&self, method: &str, path: &str, token: Option<&str>, body: &Value) -> JoinHandle<Res> {
        tokio::spawn(send(self.app.clone(), json_request(method, path, token, body)))
    }

    /// Sends `req` while the test holds `user_id`'s row locked and checks
    /// that it waits for that lock (ADR 0017: a user's writes start by
    /// locking their row). With `suspend` the account is suspended in that
    /// same transaction before the lock goes, so the request finds it gone
    /// once it has the row (the suspension is lifted after). Its answer.
    pub async fn behind_user_lock(&self, user_id: &str, suspend: bool, req: Request<Body>) -> Res {
        let what = format!("{} {}", req.method(), req.uri());
        let mut held = self.pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM `user` WHERE id = ? FOR UPDATE").bind(user_id).execute(&mut *held).await.unwrap();
        let res = tokio::spawn(send(self.app.clone(), req));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let waited = !res.is_finished();
        if suspend {
            sqlx::query("UPDATE `user` SET suspended_at = UTC_TIMESTAMP(), suspended_by = id WHERE id = ?")
                .bind(user_id)
                .execute(&mut *held)
                .await
                .unwrap();
            held.commit().await.unwrap();
        } else {
            held.rollback().await.unwrap();
        }
        let res = res.await.unwrap();
        if suspend {
            suspended(&self.pool, user_id, false).await;
        }
        assert!(waited, "{what} went on without the user's row: {}", res.json);
        res
    }

    /// Sends `req` while another transaction holds `FOR UPDATE` on the rows
    /// `held` selects (its one `?` bound to `key`). Once the request waits
    /// on them, `meanwhile` runs; then the rows are let go. Asserts the
    /// request waited.
    pub async fn behind_rows(
        &self,
        held: &str,
        key: &str,
        req: Request<Body>,
        meanwhile: impl Future<Output = ()>,
    ) -> Res {
        let what = format!("{} {}", req.method(), req.uri());
        let mut tx = self.pool.begin().await.unwrap();
        sqlx::query(sqlx::AssertSqlSafe(held)).bind(key).execute(&mut *tx).await.unwrap();
        let res = tokio::spawn(send(self.app.clone(), req));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let waited = !res.is_finished();
        meanwhile.await;
        tx.rollback().await.unwrap();
        let res = res.await.unwrap();
        assert!(waited, "{what} went on without the held rows: {}", res.json);
        res
    }

    /// [`Self::behind_user_lock`] for a JSON request.
    pub async fn waits_for_user(
        &self,
        user_id: &str,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: &Value,
    ) -> Res {
        self.behind_user_lock(user_id, false, json_request(method, path, token, body)).await
    }

    /// [`Self::behind_user_lock`] for a JSON request that finds the account
    /// suspended once it has the row.
    pub async fn gone_once_locked(
        &self,
        user_id: &str,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: &Value,
    ) -> Res {
        self.behind_user_lock(user_id, true, json_request(method, path, token, body)).await
    }

    /// A form-encoded request.
    pub async fn form(&self, method: &str, path: &str, token: Option<&str>, body: &str) -> Res {
        let req = request(method, path, token)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body.to_owned()))
            .unwrap();
        self.call(req).await
    }

    /// Waits until the first leaderboard snapshot is built.
    pub async fn boards_ready(&self) {
        let res = self.get("leaderboard/college/", None).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    }
}

/// A multipart body holding one part: `(content type header, body)`.
pub fn multipart(name: &str, filename: Option<&str>, content_type: &str, data: &[u8]) -> (String, Vec<u8>) {
    let boundary = "mulearn-rs-boundary";
    let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"").into_bytes();
    if let Some(f) = filename {
        body.extend(format!("; filename=\"{f}\"").bytes());
    }
    body.extend(format!("\r\nContent-Type: {content_type}\r\n\r\n").bytes());
    body.extend(data);
    body.extend(format!("\r\n--{boundary}--\r\n").bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

/// A request builder for `/api/v1/{path}`.
pub fn request(method: &str, path: &str, token: Option<&str>) -> axum::http::request::Builder {
    let uri = if path.starts_with('/') { path.to_owned() } else { format!("/api/v1/{path}") };
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    b
}

pub fn json_request(method: &str, path: &str, token: Option<&str>, body: &Value) -> Request<Body> {
    request(method, path, token)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn send(app: Router, req: Request<Body>) -> Res {
    let res = app.oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into()));
    Res { status, headers, bytes, json }
}

/// Calls `answer` until the value it returns equals `expected` as it was just
/// before or just after the call: other tests write the same tables
/// meanwhile. Fails after five tries. Returns what `answer` returned.
pub async fn settled<R, V, FE, FA>(expected: impl Fn() -> FE, answer: impl Fn() -> FA) -> (R, V)
where
    V: PartialEq + std::fmt::Debug,
    FE: Future<Output = V>,
    FA: Future<Output = (R, V)>,
{
    let mut tries = 0;
    loop {
        let before = expected().await;
        let (extra, got) = answer().await;
        let after = expected().await;
        tries += 1;
        if got == before || got == after || tries == 5 {
            assert!(got == before || got == after, "{got:?}\nvs {after:?}");
            return (extra, got);
        }
    }
}

/// Suspends `user_id` (or lifts it) behind its signed-in token's back: the
/// token check is cached, so only the handler's own check sees it.
pub async fn suspended(pool: &MySqlPool, user_id: &str, on: bool) {
    let sql = if on {
        "UPDATE `user` SET suspended_at = UTC_TIMESTAMP(), suspended_by = id WHERE id = ?"
    } else {
        "UPDATE `user` SET suspended_at = NULL, suspended_by = NULL WHERE id = ?"
    };
    sqlx::query(sql).bind(user_id).execute(pool).await.unwrap();
}

/// Sends every `(token, JSON body)` request at once, each on its own task,
/// and returns their statuses in completion order.
pub async fn at_once(t: &TestApp, method: &str, path: &str, requests: Vec<(String, Value)>) -> Vec<StatusCode> {
    let mut set = tokio::task::JoinSet::new();
    for (token, body) in requests {
        let req = json_request(method, path, Some(&token), &body);
        let res = send(t.app.clone(), req);
        set.spawn(async move { res.await.status });
    }
    set.join_all().await
}
