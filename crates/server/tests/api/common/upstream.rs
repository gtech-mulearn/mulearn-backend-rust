//! A fake authserver, Discord webhook and Discord OAuth token endpoint on an
//! ephemeral port.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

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

/// The test Discord app's client id.
pub const DISCORD_CLIENT: &str = "test-discord-client";

/// Discord's code exchange. The code picks the answer; a good one gets a
/// token that spells out the form it came with, so tests can check it.
async fn fake_discord_token(body: String) -> Response {
    let form: std::collections::HashMap<String, String> =
        form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    let field = |k: &str| form.get(k).cloned().unwrap_or_default();
    match field("code").as_str() {
        // A refusal that still names a token: only the status refuses it.
        "refused" => (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant", "access_token": "not-granted"})))
            .into_response(),
        "html" => "<html>ok</html>".into_response(),
        "tokenless" => Json(json!({"token_type": "Bearer"})).into_response(),
        "empty" => Json(json!({"access_token": "", "token_type": "Bearer"})).into_response(),
        code => {
            let token = ["client_id", "client_secret", "grant_type", "redirect_uri"].map(field).join("|");
            Json(json!({"access_token": format!("{token}|{code}"), "token_type": "Bearer"})).into_response()
        }
    }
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
    pub(super) async fn start() -> Self {
        let state = UpstreamState { hooks: Arc::default(), hook_calls: Arc::default() };
        let app = Router::new()
            .route("/api/v1/auth/user-authentication/", post(fake_login))
            .route("/api/v1/auth/google-mobile/", post(fake_echo))
            .route("/api/v1/auth/apple-mobile/", post(fake_echo))
            .route("/api/v1/auth/get-access-token/", post(fake_echo))
            .route("/webhook", post(fake_hook))
            .route("/rank", axum::routing::get(fake_rank))
            .route("/discord/oauth2/token", post(fake_discord_token))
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
