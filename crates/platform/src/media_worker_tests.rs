//! Unit tests of [`super`]: Django's file checks, the service key, and
//! sends to a local fake worker.

use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{post, put};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;

use super::*;
use crate::media_attach::{IG_COVER, IG_ICON};

fn pem() -> String {
    let der = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap().to_pkcs8v1().unwrap();
    format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----", STANDARD.encode(der.as_ref()))
}

fn worker(url: &str, secret: &str) -> MediaWorker {
    MediaWorker::new(&MediaSettings {
        grant_private_key: Secret::new(pem()),
        grant_key_id: "k-1".into(),
        worker_url: url.into(),
        service_secret: Secret::new(secret),
    })
    .unwrap()
}

#[test]
fn files_are_checked_in_djangos_order_with_its_texts() {
    let check = |v: Value| check_files(&IG_COVER, Some(&v));
    let png = json!({"content_type": "image/png", "size_bytes": 5_242_880});
    assert_eq!(check(json!([png])), Ok(1));
    assert_eq!(check_files(&IG_COVER, None), Err("At least one file is required".into()));
    assert_eq!(check(json!({"content_type": "image/png"})), Err("At least one file is required".into()));
    assert_eq!(check(json!([png, png])), Err("At most 1 image(s) allowed for ig_cover".into()));
    assert_eq!(check(json!(["x"])), Err("File 1: expected an object with content_type and size_bytes".into()));
    let gif = json!([{"content_type": "image/gif", "size_bytes": 10}]);
    assert_eq!(check(gif), Err("File 1: only JPEG, PNG or WebP images are allowed".into()));
    let sized = |size: Value| check(json!([{"content_type": "image/webp", "size_bytes": size}]));
    let whole = Err("File 1: size_bytes must be a positive whole number".to_owned());
    for bad in [json!(0), json!(-1), json!(1.5), json!(true), json!("10"), json!(null)] {
        assert_eq!(sized(bad.clone()), whole, "{bad}");
    }
    assert_eq!(sized(json!(5_242_881)), Err("File 1: larger than 5.0 MB".into()));
    assert_eq!(sized(json!(1)), Ok(1));
}

#[test]
fn later_files_are_numbered() {
    let list = crate::media_attach::Purpose { max_count: 3, ..IG_ICON };
    let ok = json!({"content_type": "image/jpeg", "size_bytes": 1});
    let files = json!([ok, ok, {"content_type": "image/jpeg", "size_bytes": 0}]);
    assert_eq!(check_files(&list, Some(&files)), Err("File 3: size_bytes must be a positive whole number".into()));
}

#[test]
fn urls_and_the_service_key() {
    let w = worker("https://media.example.org/", "svc-1");
    assert_eq!(w.upload_url("upl_x"), "https://media.example.org/v1/uploads/upl_x");
    assert!(w.service_key_ok(Some("svc-1")));
    assert!(!w.service_key_ok(Some("svc-2")) && !w.service_key_ok(Some("")) && !w.service_key_ok(None));
    let open = worker("https://media.example.org", "");
    assert!(!open.service_key_ok(Some("")) && !open.service_key_ok(None), "an empty secret refuses everyone");
    assert!(!format!("{w:?}").contains("svc-1"));
    assert_eq!(w.public_key().len(), 65);
}

#[test]
fn a_bad_key_names_the_setting_only() {
    let settings = MediaSettings {
        grant_private_key: Secret::new("not-a-key"),
        grant_key_id: "k".into(),
        worker_url: "https://m".into(),
        service_secret: Secret::new("s"),
    };
    let err = MediaWorker::new(&settings).unwrap_err().to_string();
    assert_eq!(err, "MEDIA_GRANT_PRIVATE_KEY is not a P-256 private key");
}

/// A fake worker: 200 for a bearer grant, 413 for more than 4 bytes; it
/// echoes nothing and records nothing.
async fn fake() -> String {
    async fn take(headers: HeaderMap, body: Bytes) -> StatusCode {
        let bearer =
            headers.get("authorization").and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("Bearer "));
        let typed = headers.get("content-type").is_some_and(|v| v == "image/png");
        match (bearer && typed, body.len()) {
            (false, _) => StatusCode::UNAUTHORIZED,
            (true, n) if n > 4 => StatusCode::PAYLOAD_TOO_LARGE,
            _ => StatusCode::OK,
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route("/v1/uploads/{id}", put(take));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn grant(w: &MediaWorker) -> UploadGrant {
    UploadGrant {
        media_id: "med_x".into(),
        upload_id: "upl_x".into(),
        upload_url: w.upload_url("upl_x"),
        upload_token: "t".into(),
        expires_in: 300,
        max_bytes: 4,
    }
}

#[tokio::test]
async fn puts_report_what_the_worker_answered() {
    let w = worker(&fake().await, "s");
    let g = grant(&w);
    assert!(w.put(&g, "image/png", Bytes::from_static(b"1234")).await.is_ok());
    assert!(matches!(w.put(&g, "image/png", Bytes::from_static(b"12345")).await, Err(PutError::Refused(413))));
    assert!(matches!(w.put(&g, "image/gif", Bytes::from_static(b"1")).await, Err(PutError::Refused(401))));
    let gone = worker("http://127.0.0.1:9", "s");
    assert!(matches!(
        gone.put(&grant(&gone), "image/png", Bytes::from_static(b"1")).await,
        Err(PutError::Unreachable(_))
    ));
}

/// What the fake batch delete saw (key header, body) and answers next.
type Calls = std::sync::Arc<std::sync::Mutex<(Vec<(String, Value)>, Vec<(u16, &'static str)>)>>;

/// A fake worker whose batch delete answers `replies` in order.
async fn deleter(replies: Vec<(u16, &'static str)>) -> (String, Calls) {
    async fn take(
        State(calls): State<Calls>,
        headers: HeaderMap,
        body: Bytes,
    ) -> (StatusCode, [(&'static str, &'static str); 1], &'static str) {
        let key = headers.get("x-media-service-key").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
        let mut calls = calls.lock().unwrap();
        calls.0.push((key, serde_json::from_slice(&body).unwrap()));
        let (status, text) = calls.1.remove(0);
        (StatusCode::from_u16(status).unwrap(), [("location", "http://127.0.0.1:9/elsewhere")], text)
    }
    let calls: Calls = std::sync::Arc::new(std::sync::Mutex::new((Vec::new(), replies)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route("/internal/media/batch-delete", post(take)).with_state(calls.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/"), calls)
}

#[tokio::test]
async fn a_batch_delete_trusts_only_a_200_list_of_the_keys_sent() {
    let replies = vec![
        (200, r#"{"deleted": ["k1", "other", "k2"]}"#),
        (500, r#"{"deleted": ["k1"]}"#),
        (302, r#"{"deleted": ["k1"]}"#),
        (200, "not json"),
        (200, r#"{"deleted": "k1"}"#),
        (200, r#"{"deleted": ["k1", 2]}"#),
    ];
    let (url, calls) = deleter(replies).await;
    let w = worker(&url, "svc-9");
    let (keys, ids) = (vec!["k1".to_owned(), "k2".to_owned(), "k3".to_owned()], vec!["m1".to_owned()]);
    let got = w.batch_delete(&keys, &ids).await.unwrap();
    assert_eq!(got, HashSet::from(["k1".to_owned(), "k2".to_owned()]), "a key nobody asked about is ignored");
    assert!(matches!(w.batch_delete(&keys, &ids).await, Err(DeleteError::Refused(500))));
    assert!(matches!(w.batch_delete(&keys, &ids).await, Err(DeleteError::Refused(302))), "no redirect is followed");
    for _ in 0..3 {
        assert!(matches!(w.batch_delete(&keys, &ids).await, Err(DeleteError::BadAnswer)));
    }
    let seen = calls.lock().unwrap().0.clone();
    assert_eq!(seen.len(), 6, "the redirect's target was never called");
    assert_eq!(seen[0], ("svc-9".to_owned(), json!({"keys": ["k1", "k2", "k3"], "media_ids": ["m1"]})));
    let gone = worker("http://127.0.0.1:9", "s");
    assert!(matches!(gone.batch_delete(&keys, &ids).await, Err(DeleteError::Unreachable(_))));
    assert_eq!((BATCH_DELETE_MAX, BATCH_DELETE_TIMEOUT), (100, Duration::from_secs(30)), "Django's limits");
}
