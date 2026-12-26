//! Fakes of the two partners on local ephemeral ports, each checking the
//! test key and recording every call.
//!
//! KKEM is one process-wide server on its own thread, because its URL is
//! stored once in the DWMS row; it answers by the jsid's first digits:
//! `91` refused, `92` not JSON, `93` no `request_status` (`update`), `94`
//! refused with a message, `95` no `data` (`jobseeker-details`), anything
//! else accepted. QSeverse is one server per test.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::{PARTNER_KEY, QS_KEY};

/// One recorded call.
#[derive(Debug, Clone)]
pub struct Call {
    /// The path (and query).
    pub path: String,
    /// The raw body.
    pub body: String,
    /// The `Authorization` header.
    pub auth: Option<String>,
    /// Whether a `Content-Type` header came.
    pub typed: bool,
}

fn record(calls: &Mutex<Vec<Call>>, path: String, headers: &HeaderMap, body: String) {
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_owned);
    calls.lock().unwrap().push(Call { path, body, auth, typed: headers.contains_key("content-type") });
}

/// The fake KKEM.
pub struct FakeKkem {
    /// Its origin.
    pub url: String,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl FakeKkem {
    /// Every call whose body names `jsid` (as the number it is sent as).
    pub fn calls_for(&self, jsid: &str) -> Vec<Call> {
        let n = jsid.trim_start_matches('0');
        let wanted = [format!("\"jsid\": {n},"), format!("\"job_seeker_id\": {n}}}")];
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| wanted.iter().any(|w| c.body.contains(w.as_str())))
            .cloned()
            .collect()
    }
}

async fn kkem_call(
    State(calls): State<Arc<Mutex<Vec<Call>>>>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: String,
) -> Response {
    record(&calls, uri.path().to_owned(), &headers, body.clone());
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(&format!("Bearer {PARTNER_KEY}")) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"request_status": false, "msg": "bad key"}))).into_response();
    }
    let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
    let id = parsed["jsid"].as_i64().or_else(|| parsed["job_seeker_id"].as_i64()).unwrap_or_default().to_string();
    let answer = match (uri.path().ends_with("muLearnId"), &id[..2.min(id.len())]) {
        (true, "91") => json!({"request_status": false, "msg": "No such jobseeker"}),
        (true, "92") => return "<html>gateway</html>".into_response(),
        (true, "93") => json!({"status": "ok"}),
        (true, _) => json!({"request_status": true}),
        (false, "94") => json!({"response": {"request_status": false, "msg": "No such jobseeker"}}),
        (false, "95") => json!({"response": {"request_status": true}}),
        (false, _) => {
            json!({"response": {"request_status": true, "data": {"job_seeker_id": parsed["job_seeker_id"], "name": "Test Seeker"}}})
        }
    };
    Json(answer).into_response()
}

/// The process-wide fake KKEM (started on first use).
pub fn kkem() -> &'static FakeKkem {
    static FAKE: OnceLock<FakeKkem> = OnceLock::new();
    FAKE.get_or_init(|| {
        let calls: Arc<Mutex<Vec<Call>>> = Arc::default();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route("/MuLearn/api/update/muLearnId", post(kkem_call))
            .route("/MuLearn/api/jobseeker-details", post(kkem_call))
            .with_state(calls.clone());
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        FakeKkem { url, calls }
    })
}

/// The fake QSeverse of one test.
#[derive(Clone)]
pub struct FakeQs {
    /// Its origin, without a trailing slash.
    pub url: String,
    calls: Arc<Mutex<Vec<Call>>>,
    templates: Arc<AtomicUsize>,
    down: Arc<AtomicBool>,
}

impl FakeQs {
    /// Every call so far.
    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    /// Makes every later call fail with a 500.
    pub fn go_down(&self) {
        self.down.store(true, Ordering::SeqCst);
    }

    /// How many times the templates were fetched.
    pub fn template_reads(&self) -> usize {
        self.templates.load(Ordering::SeqCst)
    }

    /// Starts one on the test's runtime.
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let fake = Self { url, calls: Arc::default(), templates: Arc::default(), down: Arc::default() };
        let app = Router::new()
            .route("/api/app/connected-users/search", get(qs_call))
            .route("/api/app/connected-users", get(qs_call))
            .route("/api/user/credentials", get(qs_call))
            .route("/api/issue_vc_app", post(qs_call))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }
}

async fn qs_call(
    State(f): State<FakeQs>,
    uri: axum::http::Uri,
    RawQuery(q): RawQuery,
    headers: HeaderMap,
    body: String,
) -> Response {
    let path = match &q {
        Some(q) => format!("{}?{q}", uri.path()),
        None => uri.path().to_owned(),
    };
    record(&f.calls, path, &headers, body);
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(&format!("ApiKey {QS_KEY}")) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"detail": "bad key"}))).into_response();
    }
    if f.down.load(Ordering::SeqCst) {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"detail": "down"}))).into_response();
    }
    let value = q
        .as_deref()
        .and_then(|q| form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "value"))
        .map(|(_, v)| v.into_owned());
    let answer = match uri.path() {
        "/api/app/connected-users/search" => {
            let v = value.unwrap_or_default();
            json!({"matching_users": [{"did": format!("did:test:{v}:1")}, {"did": ""}, {"did": format!("did:test:{v}:2")}]})
        }
        "/api/app/connected-users" => {
            json!([{"did": "did:test:all", "name": "Someone", "email": "someone@example.com"}])
        }
        "/api/user/credentials" => {
            let n = f.templates.fetch_add(1, Ordering::SeqCst) + 1;
            json!({"credentials": [{"id": "c1", "name": "Badge", "template_type": "badge"}], "read": n})
        }
        _ => json!([{"subject_info": {"s3_url": "https://qs.test/vc.png"}, "message": "qr"}]),
    };
    Json(answer).into_response()
}
