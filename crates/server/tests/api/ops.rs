use axum::body::Body;
use axum::http::StatusCode;
use http_body_util::BodyExt as _;
use platform::http::{OpsState, ops_router};
use tower::ServiceExt as _;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::common::{Pending, TestApp, request};

async fn raw_get(addr: std::net::SocketAddr, path: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(format!("GET {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).await.unwrap();
    out
}

/// The only test that installs the process-wide tracing subscriber and
/// metrics recorder (both can be installed once per process).
#[tokio::test]
async fn serve_answers_on_a_socket_until_shutdown() {
    let Some(pending) = Pending::new(&[]).await else { return };
    platform::telemetry::init_tracing_with("off", true);
    assert!(!platform::telemetry::init_tracing_with("off", false), "a second subscriber is refused, not a panic");
    let metrics = platform::telemetry::init_metrics().unwrap();
    let core = pending.core().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(server::serve(listener, core, metrics, async {
        let _ = stopped.await;
    }));

    let health = raw_get(addr, "/healthz").await;
    assert!(health.starts_with("HTTP/1.1 200") && health.ends_with("ok"), "{health}");
    let board = raw_get(addr, "/api/v1/leaderboard/college/").await;
    assert!(board.starts_with("HTTP/1.1 200"), "{board}");
    let scraped = raw_get(addr, "/metrics").await;
    assert!(scraped.contains("mulearn_http_requests_total"), "{scraped}");

    stop.send(()).unwrap();
    running.await.unwrap().unwrap();
    assert!(tokio::net::TcpStream::connect(addr).await.is_err(), "the listener is closed after shutdown");
}

#[tokio::test]
async fn health_readiness_and_metrics() {
    let Some(t) = TestApp::start().await else { return };
    let metrics = metrics_exporter_prometheus::PrometheusBuilder::new().build_recorder().handle();
    let ops = ops_router(OpsState { pool: t.pool.clone(), metrics });
    for (path, want) in [("/healthz", "ok"), ("/readyz", "ready")] {
        let res = ops.clone().oneshot(request("GET", path, None).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()["x-request-id"].len(), 36, "{path} has a request id");
        assert_eq!(res.into_body().collect().await.unwrap().to_bytes(), want);
    }
    let res = ops.clone().oneshot(request("GET", "/metrics", None).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Readiness fails once the database is gone.
    t.pool.close().await;
    let res = ops.oneshot(request("GET", "/readyz", None).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn unknown_routes_get_the_json_404_and_a_request_id() {
    let Some(t) = TestApp::start().await else { return };
    let res = t.get("not-migrated/", None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.json["statusCode"], 404);
    assert_eq!(res.general(), Some("Not found"));
    assert_eq!(res.headers["x-request-id"].len(), 36, "a generated request id is returned");

    let req = request("GET", "not-migrated/", None).header("x-request-id", "from-nginx-1").body(Body::empty()).unwrap();
    assert_eq!(t.call(req).await.headers["x-request-id"], "from-nginx-1");

    let res = t.json("DELETE", "leaderboard/students/", None, &serde_json::json!({})).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(res.json["statusCode"], 405);
    assert_eq!(res.general(), Some("Method \"DELETE\" not allowed."));
    assert!(res.headers["allow"].to_str().unwrap().contains("GET"), "axum keeps the Allow header");
}

const ORIGIN: &str = "https://app.mulearn.org";

#[tokio::test]
async fn request_ids_are_kept_only_when_safe() {
    let Some(t) = TestApp::start().await else { return };
    let long = "a".repeat(65);
    for bad in ["", "has space", "quote\"", long.as_str()] {
        let req = request("GET", "leaderboard/college/", None).header("x-request-id", bad).body(Body::empty()).unwrap();
        let res = t.call(req).await;
        let id = res.headers["x-request-id"].to_str().unwrap();
        assert_eq!(id.len(), 36, "{bad:?} is replaced by a new id");
    }
    // Refused tokens and other errors carry the id too.
    let req = request("GET", "dashboard/profile/user-profile/", Some("not-a-token"))
        .header("x-request-id", "abc-123")
        .body(Body::empty())
        .unwrap();
    let res = t.call(req).await;
    assert_eq!(res.json["statusCode"], 1000, "{}", res.json);
    assert_eq!(res.headers["x-request-id"], "abc-123");
}

#[tokio::test]
async fn browsers_get_djangos_cors_and_security_headers() {
    let Some(t) = TestApp::start().await else { return };
    let security = [
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
    ];

    let req = request("GET", "leaderboard/college/", None).header("origin", ORIGIN).body(Body::empty()).unwrap();
    let res = t.call(req).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["access-control-allow-origin"], "*");
    assert_eq!(res.headers["access-control-expose-headers"], "x-request-id");
    assert!(res.headers.get("access-control-allow-methods").is_none(), "only preflights list methods");
    for (name, value) in security {
        assert_eq!(res.headers[name], value, "{name}");
    }

    // No Origin (not a browser): no CORS headers, security headers still sent.
    let res = t.get("leaderboard/college/", None).await;
    assert!(res.headers.get("access-control-allow-origin").is_none());
    assert_eq!(res.headers["x-frame-options"], "DENY");

    // Refused tokens and unknown routes: the browser must be able to read the error.
    for (path, token) in [("dashboard/profile/user-profile/", Some("not-a-token")), ("not-migrated/", None)] {
        let req = request("GET", path, token).header("origin", ORIGIN).body(Body::empty()).unwrap();
        let res = t.call(req).await;
        assert!(res.status.is_client_error(), "{path}: {}", res.status);
        assert_eq!(res.headers["access-control-allow-origin"], "*", "{path}");
        assert_eq!(res.headers["x-content-type-options"], "nosniff", "{path}");
    }

    // Preflights: answered before routing or login, on any path.
    for path in ["dashboard/profile/user-profile/", "leaderboard/college/", "not-migrated/"] {
        let req = request("OPTIONS", path, None)
            .header("origin", ORIGIN)
            .header("access-control-request-method", "PATCH")
            .header("access-control-request-headers", "authorization,content-type")
            .body(Body::empty())
            .unwrap();
        let res = t.call(req).await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
        assert!(res.bytes.is_empty(), "{path}");
        assert_eq!(res.headers["access-control-allow-origin"], "*");
        assert_eq!(res.headers["access-control-allow-methods"], platform::browser::ALLOW_METHODS);
        assert_eq!(res.headers["access-control-allow-headers"], platform::browser::ALLOW_HEADERS);
        assert_eq!(res.headers["access-control-max-age"], platform::browser::MAX_AGE);
        assert!(res.headers.get("x-frame-options").is_none(), "Django sends no security headers on a preflight");
        assert_eq!(res.headers["x-request-id"].len(), 36);
    }
}
