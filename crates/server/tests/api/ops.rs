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
}
