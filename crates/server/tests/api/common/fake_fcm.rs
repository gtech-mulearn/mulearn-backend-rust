//! A fake of Google's token endpoint and FCM on an ephemeral local port,
//! with a throwaway service account: test pushes never reach Google and
//! never read real credentials.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// The access token the fake hands out.
pub const ACCESS: &str = "test-fcm-access";

/// The running fake.
#[derive(Clone)]
pub struct FakeFcm {
    /// Its origin.
    pub url: String,
    /// The messages sent, oldest first.
    pub sends: Arc<Mutex<Vec<Value>>>,
    /// Token requests served.
    pub token_calls: Arc<AtomicUsize>,
    refuse_tokens: Arc<AtomicBool>,
}

async fn token(State(f): State<FakeFcm>, body: String) -> (StatusCode, Json<Value>) {
    f.token_calls.fetch_add(1, Ordering::SeqCst);
    let form: std::collections::HashMap<String, String> =
        form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    let granted = form.get("grant_type").map(String::as_str) == Some("urn:ietf:params:oauth:grant-type:jwt-bearer");
    if f.refuse_tokens.load(Ordering::SeqCst) || !granted || !form.contains_key("assertion") {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant"})));
    }
    (StatusCode::OK, Json(json!({"access_token": ACCESS, "expires_in": 3600, "token_type": "Bearer"})))
}

/// Answers by the token's end: `-dead` is unregistered, `-soft` is
/// unavailable, anything else is delivered.
async fn send(State(f): State<FakeFcm>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(&format!("Bearer {ACCESS}")) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"status": "UNAUTHENTICATED"}})));
    }
    let token = body["message"]["token"].as_str().unwrap_or_default().to_owned();
    f.sends.lock().unwrap().push(body);
    if token.ends_with("-dead") {
        let detail =
            json!({"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": "UNREGISTERED"});
        return (StatusCode::NOT_FOUND, Json(json!({"error": {"status": "NOT_FOUND", "details": [detail]}})));
    }
    if token.ends_with("-soft") {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": {"status": "UNAVAILABLE"}})));
    }
    (StatusCode::OK, Json(json!({"name": "projects/mulearn-rs-test/messages/1"})))
}

impl FakeFcm {
    /// Starts the fake.
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            sends: Arc::default(),
            token_calls: Arc::default(),
            refuse_tokens: Arc::default(),
        };
        let app = Router::new()
            .route("/token", post(token))
            .route("/v1/projects/mulearn-rs-test/messages:send", post(send))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        fake
    }

    /// App settings that send through this fake with a throwaway account.
    pub fn overrides(&self) -> [(String, String); 2] {
        let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let der = AsDer::<Pkcs8V1Der>::as_der(&key).unwrap();
        let pem =
            format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", STANDARD.encode(der.as_ref()));
        let account = json!({"type": "service_account", "project_id": "mulearn-rs-test", "private_key": pem,
                             "client_email": "push@mulearn-rs-test.example", "token_uri": format!("{}/token", self.url)});
        [("FIREBASE_CREDENTIALS".into(), account.to_string()), ("MULEARN_RS_FCM_BASE_URL".into(), self.url.clone())]
    }

    /// Makes the token endpoint refuse every request.
    pub fn refuse_tokens(&self) {
        self.refuse_tokens.store(true, Ordering::SeqCst);
    }

    /// The tokens messages were sent to, oldest first.
    pub fn sent_to(&self) -> Vec<String> {
        self.sends
            .lock()
            .unwrap()
            .iter()
            .map(|m| m["message"]["token"].as_str().unwrap_or_default().to_owned())
            .collect()
    }
}
