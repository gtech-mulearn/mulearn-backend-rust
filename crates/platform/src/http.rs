//! Cross-cutting HTTP layers and the operational endpoints.
//!
//! Every request gets an `x-request-id` ([`crate::request_id`]), a tracing
//! span carrying it and, after login, the user id, one access-log line at
//! `info`, Django's CORS and security headers ([`crate::browser`]), a
//! deadline, panic isolation and Prometheus metrics. `/healthz` answers while
//! the process runs; `/readyz` also checks MySQL.
//!
//! The access log is the `tower_http::trace::on_response` target: silence it
//! with `RUST_LOG=info,tower_http=warn` (the benchmark scripts run at `warn`).

use std::time::{Duration, Instant};

use axum::extract::{MatchedPath, Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Router};
use metrics_exporter_prometheus::PrometheusHandle;
use sqlx::MySqlPool;
use tower::ServiceBuilder;
use tower_http::LatencyUnit;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::sensitive_headers::SetSensitiveRequestHeadersLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use tracing::Level;

use crate::envelope::{ApiError, INTERNAL_MESSAGE};
use crate::{browser, request_id};

/// Wraps the application router with the standard layers.
pub fn with_layers<S: Clone + Send + Sync + 'static>(router: Router<S>, timeout: Duration) -> Router<S> {
    let trace = TraceLayer::new_for_http()
        .make_span_with(|req: &Request| {
            let id = req.headers().get(&request_id::HEADER).and_then(|v| v.to_str().ok()).unwrap_or("-");
            tracing::info_span!(
                "http",
                method = %req.method(),
                route = %logged_route(req),
                request_id = %id,
                user_id = tracing::field::Empty,
            )
        })
        .on_response(DefaultOnResponse::new().level(Level::INFO).latency_unit(LatencyUnit::Millis));
    router.layer(middleware::from_fn(record_metrics)).layer(
        ServiceBuilder::new()
            .layer(SetSensitiveRequestHeadersLayer::new([axum::http::header::AUTHORIZATION]))
            .layer(middleware::from_fn(request_id::middleware))
            .layer(trace)
            .layer(middleware::from_fn(browser::middleware))
            .layer(CatchPanicLayer::custom(|_| panic_response()))
            .layer(TimeoutLayer::with_status_code(StatusCode::GATEWAY_TIMEOUT, timeout)),
    )
}

/// The route template the request matched, never the path itself
/// (W2-USR-33). `unmatched` for a path no route serves.
fn logged_route(req: &Request) -> &str {
    req.extensions().get::<MatchedPath>().map_or("unmatched", MatchedPath::as_str)
}

fn panic_response() -> Response {
    metrics::counter!("mulearn_panics_total").increment(1);
    ApiError::internal(anyhow::anyhow!("handler panicked")).into_response()
}

async fn record_metrics(req: Request, next: Next) -> Response {
    let start = Instant::now();
    let route = req.extensions().get::<MatchedPath>().map_or_else(|| "unmatched".to_owned(), |p| p.as_str().to_owned());
    let method = req.method().to_string();
    let res = next.run(req).await;
    let status = res.status().as_u16().to_string();
    metrics::histogram!("mulearn_http_request_seconds", "route" => route.clone(), "method" => method.clone())
        .record(start.elapsed().as_secs_f64());
    metrics::counter!("mulearn_http_requests_total", "route" => route, "method" => method, "status" => status)
        .increment(1);
    res
}

/// State for the operational routes.
#[derive(Clone)]
pub struct OpsState {
    /// Pool checked by `/readyz`.
    pub pool: MySqlPool,
    /// Renders `/metrics`.
    pub metrics: PrometheusHandle,
}

/// `/healthz`, `/readyz`, `/metrics`, each with a request id. They are for the
/// load balancer and Prometheus: nginx must not route them from the internet.
pub fn ops_router(state: OpsState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(ready))
        .route("/metrics", get(|State(s): State<OpsState>| async move { s.metrics.render() }))
        .with_state(state)
        .layer(middleware::from_fn(request_id::middleware))
}

async fn ready(State(s): State<OpsState>) -> Response {
    match tokio::time::timeout(Duration::from_secs(2), sqlx::query("SELECT 1").execute(&s.pool)).await {
        Ok(Ok(_)) => "ready".into_response(),
        _ => (StatusCode::SERVICE_UNAVAILABLE, INTERNAL_MESSAGE).into_response(),
    }
}

/// Marks an answer from the two fallbacks below: no route took the request.
/// It is a response extension, so it never reaches the wire; the OpenAPI
/// tests read it to prove that every documented operation is routed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unrouted;

/// Django's 405 envelope for a method a served path does not take. Set it
/// with `Router::method_not_allowed_fallback` after every route is added;
/// axum keeps the `Allow` header.
#[allow(clippy::unused_async)] // axum handlers are async
pub async fn method_not_allowed(method: Method) -> (Extension<Unrouted>, ApiError) {
    (Extension(Unrouted), ApiError::MethodNotAllowed(method.to_string()))
}

/// JSON 404 for paths the Rust API does not serve.
#[allow(clippy::unused_async)] // axum handlers are async
pub async fn not_found() -> (Extension<Unrouted>, ApiError) {
    (Extension(Unrouted), ApiError::NotFound)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use axum::body::Body;
    use tower::ServiceExt;

    use super::*;

    /// The log lines written while a test runs.
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl Write for Lines {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn the_access_log_names_the_route_never_the_path() {
        let lines = Lines::default();
        let writer = lines.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .with_max_level(Level::INFO)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let routes = Router::new().route("/reset/{token}/", get(|| async { "ok" })).fallback(not_found);
        let app = with_layers(routes, Duration::from_secs(5));
        for path in ["/reset/secret-token/", "/elsewhere/secret-token/"] {
            app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        }
        let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        assert!(text.contains("route=/reset/{token}/"), "{text}");
        assert!(text.contains("route=unmatched"), "{text}");
        assert!(!text.contains("secret-token"), "{text}");
    }

    #[tokio::test]
    async fn only_the_fallbacks_mark_an_answer_unrouted() {
        let app = Router::new()
            .route("/a/", get(|| async { "ok" }))
            .fallback(not_found)
            .method_not_allowed_fallback(method_not_allowed);
        let send = |method: Method, path: &str| {
            app.clone().oneshot(Request::builder().method(method).uri(path).body(Body::empty()).unwrap())
        };
        let answer = |r: Response| (r.status(), r.extensions().get::<Unrouted>().copied());
        assert_eq!(answer(send(Method::GET, "/a/").await.unwrap()), (StatusCode::OK, None));
        assert_eq!(answer(send(Method::GET, "/b/").await.unwrap()), (StatusCode::NOT_FOUND, Some(Unrouted)));
        let wrong = send(Method::POST, "/a/").await.unwrap();
        assert_eq!(wrong.headers()["allow"], "GET,HEAD");
        assert_eq!(answer(wrong), (StatusCode::METHOD_NOT_ALLOWED, Some(Unrouted)));
    }
}
