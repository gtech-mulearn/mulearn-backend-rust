//! Unit tests of [`super`]: the account, the signed token request, and
//! sends to a local fake of Google's token endpoint and FCM.

use std::sync::atomic::{AtomicUsize, Ordering};

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};

use super::*;

/// A throwaway key, as PKCS#8 PEM, and its public key.
fn throwaway() -> (String, Vec<u8>) {
    let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der = AsDer::<aws_lc_rs::encoding::Pkcs8V1Der>::as_der(&key).unwrap();
    let b64 = STANDARD.encode(der.as_ref());
    let lines: Vec<&str> = b64.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap()).collect();
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", lines.join("\n"));
    (pem, aws_lc_rs::signature::KeyPair::public_key(&key).as_ref().to_vec())
}

fn account_json(pem: &str, token_uri: &str) -> String {
    json!({"type": "service_account", "project_id": "p-test", "client_email": "push@p-test.example",
           "private_key": pem, "token_uri": token_uri})
    .to_string()
}

fn claims(jwt: &str) -> Value {
    let part = jwt.split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap()
}

#[test]
fn the_token_request_is_signed_by_the_account_key() {
    let (pem, public) = throwaway();
    let acct = parse_account(&account_json(&pem, "http://t.test/token")).unwrap();
    assert_eq!((acct.email.as_str(), acct.project_id.as_str()), ("push@p-test.example", "p-test"));
    let jwt = assertion(&acct.email, &acct.token_uri, 1_000, &acct.key).unwrap();
    let (signed, sig) = jwt.rsplit_once('.').unwrap();
    let key = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &public);
    assert!(key.verify(signed.as_bytes(), &URL_SAFE_NO_PAD.decode(sig).unwrap()).is_ok());
    assert_eq!(URL_SAFE_NO_PAD.decode(jwt.split('.').next().unwrap()).unwrap(), br#"{"alg":"RS256","typ":"JWT"}"#);
    assert_eq!(
        claims(&jwt),
        json!({"iss": "push@p-test.example", "scope": SCOPE, "aud": "http://t.test/token", "iat": 1000, "exp": 4600})
    );
}

#[test]
fn an_account_needs_each_field() {
    let (pem, _) = throwaway();
    let full: Value = serde_json::from_str(&account_json(&pem, "http://t.test/token")).unwrap();
    for (key, why) in
        [("private_key", "no private key"), ("client_email", "no client_email"), ("project_id", "no project_id")]
    {
        let mut v = full.clone();
        v[key] = json!("");
        assert!(matches!(parse_account(&v.to_string()), Err(FcmError::Credentials(w)) if w == why), "{key}");
    }
    let mut v = full.clone();
    v["private_key"] = json!("-----BEGIN PRIVATE KEY-----\nAAEC\n-----END PRIVATE KEY-----");
    assert!(matches!(parse_account(&v.to_string()), Err(FcmError::Credentials("unreadable private key"))));
    v = full;
    v.as_object_mut().unwrap().remove("token_uri");
    assert_eq!(parse_account(&v.to_string()).unwrap().token_uri, TOKEN_URI);
    assert!(matches!(parse_account("[1]"), Err(FcmError::Credentials("no private key"))));
    assert!(matches!(parse_account("{"), Err(FcmError::Credentials("not JSON"))));
}

#[test]
fn error_codes_fall_back_by_http_status() {
    let mismatch = json!({"error": {"status": "PERMISSION_DENIED", "details": [{"@type": FCM_ERROR, "errorCode": "SENDER_ID_MISMATCH"}]}});
    assert_eq!(error_code(403, &mismatch), "SENDER_ID_MISMATCH");
    let quota = json!({"error": {"status": "RESOURCE_EXHAUSTED", "details": [{"@type": FCM_ERROR, "errorCode": "QUOTA_EXCEEDED"}]}});
    assert_eq!(error_code(429, &quota), "RESOURCE_EXHAUSTED");
    let other_type = json!({"error": {"details": [{"@type": "x", "errorCode": "UNREGISTERED"}]}});
    assert_eq!(error_code(404, &other_type), "NOT_FOUND");
    let blank = json!({"error": {"status": ""}});
    for (status, code) in [
        (400, "INVALID_ARGUMENT"),
        (401, "UNAUTHENTICATED"),
        (403, "PERMISSION_DENIED"),
        (409, "CONFLICT"),
        (412, "FAILED_PRECONDITION"),
        (500, "INTERNAL"),
        (503, "UNAVAILABLE"),
    ] {
        assert_eq!(error_code(status, &blank), code, "{status}");
    }
}

#[derive(Clone, Default)]
struct Fake {
    tokens: Arc<AtomicUsize>,
    sends: Arc<std::sync::Mutex<Vec<(String, Value)>>>,
}

async fn fake_token(State(f): State<Fake>, headers: HeaderMap, body: String) -> Json<Value> {
    f.tokens.fetch_add(1, Ordering::SeqCst);
    assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
    let form: std::collections::HashMap<String, String> =
        form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    assert_eq!(form["grant_type"], "urn:ietf:params:oauth:grant-type:jwt-bearer");
    assert_eq!(claims(&form["assertion"])["iss"], "push@p-test.example");
    Json(json!({"access_token": "fake-access", "expires_in": 3600, "token_type": "Bearer"}))
}

async fn fake_send(State(f): State<Fake>, headers: HeaderMap, Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
    let auth = headers["authorization"].to_str().unwrap().to_owned();
    let token = body["message"]["token"].as_str().unwrap().to_owned();
    f.sends.lock().unwrap().push((auth, body));
    match token.as_str() {
        "gone" => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": {"status": "NOT_FOUND",
            "details": [{"@type": FCM_ERROR, "errorCode": "UNREGISTERED"}]}})),
        ),
        "busy" => (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": {"status": "UNAVAILABLE"}}))),
        _ => (StatusCode::OK, Json(json!({"name": "projects/p-test/messages/1"}))),
    }
}

/// A client for a fake on an ephemeral port, with the credentials
/// `credentials` makes from the fake's origin.
async fn client(credentials: impl FnOnce(&str) -> Option<String>) -> (Fcm, Fake) {
    let fake = Fake::default();
    let app = Router::new()
        .route("/token", post(fake_token))
        .route("/fcm/v1/projects/p-test/messages:send", post(fake_send))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let base = format!("{url}/fcm/");
    let mut vars =
        vec![("SECRET_KEY", "k"), ("DATABASE_USER", "u"), ("DATABASE_NAME", "d"), ("MULEARN_RS_FCM_BASE_URL", &base)];
    let creds = credentials(&url);
    if let Some(c) = creds.as_deref() {
        vars.push(("FIREBASE_CREDENTIALS", c));
    }
    let map: std::collections::HashMap<&str, &str> = vars.into_iter().collect();
    let settings = Settings::from_lookup(|k| map.get(k).map(|v| (*v).to_owned())).unwrap();
    (Fcm::new(&settings, reqwest::Client::new()), fake)
}

#[tokio::test]
async fn sends_report_each_token_and_keep_the_access_token() {
    let (pem, _) = throwaway();
    let (fcm, fake) = client(|url| Some(account_json(&pem, &format!("{url}/token")))).await;
    let data: Map<String, Value> = serde_json::from_value(json!({"route": "", "kind": "TEST"})).unwrap();
    let tokens = ["ok-1", "gone", "busy"].map(str::to_owned);
    let out = fcm.send_multicast(&tokens, "T", "B", &data).await.unwrap();
    let codes: Vec<(bool, Option<&str>, bool)> =
        out.iter().map(|r| (r.ok, r.error_code.as_deref(), r.dead())).collect();
    assert_eq!(codes, [(true, None, false), (false, Some("UNREGISTERED"), true), (false, Some("UNAVAILABLE"), false)]);
    assert_eq!(out.iter().map(|r| r.token.as_str()).collect::<Vec<_>>(), ["ok-1", "gone", "busy"]);
    fcm.send_multicast(&tokens[..1], "T", "B", &data).await.unwrap();
    assert_eq!(fake.tokens.load(Ordering::SeqCst), 1, "the access token is kept");
    let sends = fake.sends.lock().unwrap().clone();
    assert_eq!(sends.len(), 4);
    assert!(sends.iter().all(|(auth, _)| auth == "Bearer fake-access"));
    assert_eq!(sends[0].1, message("ok-1", "T", "B", &data));
    assert_eq!(fcm.send_multicast(&[], "T", "B", &data).await.unwrap(), []);
    let many = vec!["t".to_owned(); MAX_TOKENS_PER_CALL + 1];
    assert!(matches!(fcm.send_multicast(&many, "T", "B", &data).await, Err(FcmError::TooMany)));
    assert_eq!(fake.sends.lock().unwrap().len(), 4, "nothing more was sent");
}

#[tokio::test]
async fn credentials_come_from_json_or_a_file_and_failures_fail_the_call() {
    let (pem, _) = throwaway();
    let data = Map::new();
    let one = ["t".to_owned()];
    let (fcm, fake) = client(|_| None).await;
    assert!(matches!(fcm.send_multicast(&one, "T", "B", &data).await, Err(FcmError::Credentials("not configured"))));
    let (fcm, _) = client(|_| Some("/nonexistent/mulearn-rs-fcm.json".into())).await;
    assert!(matches!(fcm.send_multicast(&one, "T", "B", &data).await, Err(FcmError::Credentials(_))));
    // A file account whose token endpoint refuses: the whole call fails.
    let path = std::env::temp_dir().join(format!("mulearn-rs-fcm-{}.json", uuid::Uuid::new_v4().simple()));
    let file = path.to_str().unwrap().to_owned();
    let (fcm, refused) = client(|url| {
        std::fs::write(&path, account_json(&pem, &format!("{url}/missing"))).unwrap();
        Some(file)
    })
    .await;
    assert!(matches!(fcm.send_multicast(&one, "T", "B", &data).await, Err(FcmError::Token(_))));
    std::fs::remove_file(&path).unwrap();
    assert_eq!(fake.tokens.load(Ordering::SeqCst) + refused.tokens.load(Ordering::SeqCst), 0);
    assert!(fake.sends.lock().unwrap().is_empty() && refused.sends.lock().unwrap().is_empty());
}
