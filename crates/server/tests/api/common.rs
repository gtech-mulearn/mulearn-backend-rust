//! Test harness: the real router on a local throwaway database, a fake
//! authserver and Discord webhook, signed tokens and fixture lookups.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use base64::Engine as _;
use hmac::{Hmac, Mac};
use http_body_util::BodyExt as _;
use platform::Core;
use platform::config::Settings;
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::MySqlPool;
use tower::ServiceExt as _;

/// HS256 key the test server trusts (never the real `SECRET_KEY`).
pub const SECRET: &str = "mulearn-rs-integration-test-key";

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

/// A fake authserver and Discord webhook on an ephemeral port.
#[derive(Clone)]
pub struct Upstream {
    pub url: String,
    pub hooks: Arc<Mutex<Vec<String>>>,
    hook_calls: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct UpstreamState {
    hooks: Arc<Mutex<Vec<String>>>,
    hook_calls: Arc<AtomicUsize>,
}

async fn fake_login(Json(body): Json<Value>) -> Response {
    match body["emailOrMuid"].as_str() {
        Some("ok@mulearn.test") => Json(json!({
            "hasError": false, "statusCode": 200, "message": {"general": ["Login successful"]},
            "response": {"accessToken": "access-t", "refreshToken": "refresh-t", "forwarded": body},
        }))
        .into_response(),
        Some("html@mulearn.test") => (StatusCode::BAD_GATEWAY, "<html>bad gateway</html>").into_response(),
        Some("list@mulearn.test") => Json(json!([1, 2])).into_response(),
        Some("plain@mulearn.test") => (StatusCode::UNAUTHORIZED, Json(json!({"hasError": true}))).into_response(),
        _ => (
            StatusCode::BAD_REQUEST,
            Json(json!({"hasError": true, "statusCode": 400, "message": {"general": ["Invalid credentials"]}})),
        )
            .into_response(),
    }
}

async fn fake_echo(headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
    let rid = headers.get("x-request-id").and_then(|v| v.to_str().ok());
    Json(json!({"hasError": false, "statusCode": 200, "message": {"general": []},
                "response": {"forwarded": body, "requestId": rid}}))
}

/// GTA Sandshore's college counts.
async fn fake_rank() -> Json<Value> {
    Json(json!({"CET Trivandrum": 2, "MEC": 1, "cettrivandrum": "3"}))
}

/// The first delivery is throttled (429 + Retry-After) to exercise the retry.
async fn fake_hook(State(s): State<UpstreamState>, Json(body): Json<Value>) -> Response {
    if s.hook_calls.fetch_add(1, Ordering::SeqCst) == 0 {
        return (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "0.01")]).into_response();
    }
    s.hooks.lock().unwrap().push(body["content"].as_str().unwrap_or_default().to_owned());
    StatusCode::NO_CONTENT.into_response()
}

impl Upstream {
    async fn start() -> Self {
        let state = UpstreamState { hooks: Arc::default(), hook_calls: Arc::default() };
        let app = Router::new()
            .route("/api/v1/auth/user-authentication/", post(fake_login))
            .route("/api/v1/auth/google-mobile/", post(fake_echo))
            .route("/api/v1/auth/apple-mobile/", post(fake_echo))
            .route("/api/v1/auth/get-access-token/", post(fake_echo))
            .route("/webhook", post(fake_hook))
            .route("/rank", axum::routing::get(fake_rank))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, hooks: state.hooks, hook_calls: state.hook_calls }
    }

    /// Waits up to 5 s for a webhook message equal to `text`.
    pub async fn wait_for_hook(&self, text: &str) {
        for _ in 0..100 {
            if self.hooks.lock().unwrap().iter().any(|h| h == text) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "webhook {text:?} not delivered; got {:?} after {} calls",
            self.hooks.lock().unwrap(),
            self.hook_calls.load(Ordering::SeqCst)
        );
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
        set(&mut vars, "MEDIA_PUBLIC_BASE_URL", "http://img.test/");
        set(&mut vars, "AUTH_DOMAIN", &upstream.url);
        set(&mut vars, "DISCORD_WEBHOOK_LINK", &format!("{}/webhook", upstream.url));
        set(&mut vars, "MULEARN_RS_GTA_RANK_URL", &format!("{}/rank", upstream.url));
        set(&mut vars, "MULEARN_RS_MEDIA_ROOT", media.to_str().unwrap());
        set(&mut vars, "MULEARN_RS_DB_MAX_CONNECTIONS", "6");
        set(&mut vars, "MULEARN_RS_DJANGO_CACHE_REDIS", "redis://127.0.0.1:6390/1");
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
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json =
            serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into()));
        Res { status, headers, bytes, json }
    }

    /// `GET path` (under `/api/v1/`), optionally with a token.
    pub async fn get(&self, path: &str, token: Option<&str>) -> Res {
        self.call(request("GET", path, token).body(Body::empty()).unwrap()).await
    }

    /// A JSON request.
    pub async fn json(&self, method: &str, path: &str, token: Option<&str>, body: &Value) -> Res {
        let req = request(method, path, token)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.call(req).await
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

/// A request builder for `/api/v1/{path}`.
pub fn request(method: &str, path: &str, token: Option<&str>) -> axum::http::request::Builder {
    let uri = if path.starts_with('/') { path.to_owned() } else { format!("/api/v1/{path}") };
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    b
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

/// Sends every `(token, JSON body)` request at once, each on its own task,
/// and returns their statuses in completion order.
pub async fn at_once(t: &TestApp, method: &str, path: &str, requests: Vec<(String, Value)>) -> Vec<StatusCode> {
    let mut set = tokio::task::JoinSet::new();
    for (token, body) in requests {
        let app = t.app.clone();
        let req = request(method, path, Some(&token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        set.spawn(async move { app.oneshot(req).await.unwrap().status() });
    }
    set.join_all().await
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Signs any payload with [`SECRET`] (HS256).
pub fn sign(payload: &Value) -> String {
    let input = format!("{}.{}", b64(br#"{"alg":"HS256","typ":"JWT"}"#), b64(payload.to_string().as_bytes()));
    let mut mac = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(input.as_bytes());
    format!("{input}.{}", b64(&mac.finalize().into_bytes()))
}

/// A valid main access token for one user (one hour).
pub fn token(user: &Fixture) -> String {
    let now = chrono::Utc::now();
    sign(&json!({
        "id": user.id,
        "muid": user.muid,
        "roles": [],
        "expiry": (now + chrono::Duration::hours(1)).format("%Y-%m-%d %H:%M:%S+00:00").to_string(),
        "tokenType": "access",
        "iat": now.timestamp(),
    }))
}

/// A user picked from the seeded data.
#[derive(Debug, Clone)]
pub struct Fixture {
    pub id: String,
    pub muid: String,
}

/// Students that appear on the boards: active, in the guild, Student role, a college.
pub const ON_BOARD: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL AND u.exist_in_guild = 1
    AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id AND r.title = 'Student')
    AND EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                WHERE l.user_id = u.id AND o.org_type = 'College')";

/// Active users with a public profile.
pub const PUBLIC: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.is_public = 1)";

/// The `offset`-th user (by id) matching `filter`. Each test uses its own
/// offset so parallel tests never write to the same user.
pub async fn pick(pool: &MySqlPool, filter: &str, offset: u32) -> Fixture {
    let sql = format!("SELECT u.id, u.muid FROM `user` u WHERE {filter} ORDER BY u.id LIMIT 1 OFFSET {offset}");
    let (id, muid): (String, String) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap_or_else(|e| panic!("no fixture for {filter} at {offset}: {e}"));
    Fixture { id, muid }
}

/// A one-pixel PNG.
pub const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8,
    6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 13, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0, 1, 0, 0, 5, 0, 1,
    0x0d, 0x0a, 0x2d, 0xb4, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, b'B', 0x60, 0x82,
];

/// Writes `user/<kind>/<id>.png` under the media root.
pub fn put_picture(media: &Path, kind: &str, id: &str) {
    let dir = media.join("user").join(kind);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.png")), PNG).unwrap();
}

/// Percent-encodes every byte but ASCII letters and digits.
pub fn form_encode(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// The events `user` may see (ADR 0030) as SQL on events `e`, written
/// independently of `events::visibility` (`None`: anonymous).
pub fn visible_events(user: Option<&str>) -> String {
    let Some(id) = user else { return "e.scope = 'global'".to_owned() };
    let orgs = format!("SELECT org_id FROM user_organization_link WHERE user_id = '{id}' AND verified = 1");
    let igs = format!("SELECT ig_id FROM user_ig_link WHERE user_id = '{id}'");
    format!(
        "(e.scope = 'global' OR (e.scope IN ('campus', 'company') AND e.scope_org_id IN ({orgs}))
          OR (e.scope = 'ig' AND e.scope_ig_id IN ({igs}))
          OR (e.scope = 'campus_ig' AND e.scope_org_id IN ({orgs}) AND e.scope_ig_id IN ({igs})))"
    )
}
