//! A fake of Google's token endpoint and FCM on 127.0.0.1 for the push
//! tests, with a throwaway service account. A token starting `dead-` is
//! answered UNREGISTERED, `soft-` a 500; any other is delivered and kept.

use std::sync::{Arc, Mutex, OnceLock};

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use base64::Engine as _;
use platform::config::{Secret, Settings};
use serde_json::{Value, json};

/// One delivered send: the token and FCM's message.
pub type Got = (String, Value);

/// A running fake.
#[derive(Clone)]
pub struct Fake {
    /// Its origin.
    pub url: String,
    got: Arc<Mutex<Vec<Got>>>,
}

/// A throwaway RSA key as PKCS#8 PEM, made once per test binary.
fn pem() -> &'static str {
    static PEM: OnceLock<String> = OnceLock::new();
    PEM.get_or_init(|| {
        let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let der = AsDer::<aws_lc_rs::encoding::Pkcs8V1Der>::as_der(&key).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(der.as_ref());
        let lines: Vec<&str> = b64.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap()).collect();
        format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", lines.join("\n"))
    })
}

async fn token() -> Json<Value> {
    Json(json!({"access_token": "fake-access", "expires_in": 3600}))
}

async fn send(State(got): State<Arc<Mutex<Vec<Got>>>>, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let message = body["message"].clone();
    let token = message["token"].as_str().unwrap_or("").to_owned();
    if token.starts_with("dead-") {
        let detail =
            json!({"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": "UNREGISTERED"});
        return (StatusCode::NOT_FOUND, Json(json!({"error": {"status": "NOT_FOUND", "details": [detail]}})));
    }
    if token.starts_with("soft-") {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": {"status": "INTERNAL"}})));
    }
    got.lock().unwrap().push((token, message));
    (StatusCode::OK, Json(json!({"name": "projects/p-test/messages/1"})))
}

impl Fake {
    /// Starts one.
    pub async fn start() -> Self {
        let got: Arc<Mutex<Vec<Got>>> = Arc::default();
        let app = axum::Router::new()
            .route("/token", post(token))
            .route("/v1/projects/p-test/messages:send", post(send))
            .with_state(Arc::clone(&got));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, got }
    }

    /// Points `settings` at this fake, push configured.
    pub fn configure(&self, settings: &mut Settings) {
        let account = json!({"type": "service_account", "project_id": "p-test", "client_email": "push@p-test.example",
                             "private_key": pem(), "token_uri": format!("{}/token", self.url)});
        settings.push_configured = true;
        settings.firebase_credentials = Some(Secret::new(account.to_string()));
        settings.fcm_base_url = self.url.clone();
    }

    /// Every delivered send so far.
    pub fn got(&self) -> Vec<Got> {
        self.got.lock().unwrap().clone()
    }

    /// The delivered tokens, sorted.
    pub fn tokens(&self) -> Vec<String> {
        let mut t: Vec<String> = self.got().into_iter().map(|(t, _)| t).collect();
        t.sort();
        t
    }
}
