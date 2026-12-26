//! Unit tests of [`super`]: Django's file checks, the service key, and
//! sends to a local fake worker.

use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::put;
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
