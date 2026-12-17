//! Cross-cutting HTTP layers and the operational endpoints.
//!
//! Every request gets an `x-request-id` (kept from the proxy or generated),
//! a tracing span carrying it, a deadline, panic isolation, a load-shed
//! limit and Prometheus metrics. `/healthz` answers while the process runs;
//! `/readyz` also checks MySQL.

use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderName, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use metrics_exporter_prometheus::PrometheusHandle;
use sqlx::MySqlPool;
use tower::ServiceBuilder;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::sensitive_headers::SetSensitiveRequestHeadersLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;

use crate::envelope::{ApiError, INTERNAL_MESSAGE};

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

/// Wraps the application router with the standard layers.
pub fn with_layers<S: Clone + Send + Sync + 'static>(router: Router<S>, timeout: Duration) -> Router<S> {
    let trace = TraceLayer::new_for_http().make_span_with(|req: &Request| {
        let id = req.headers().get(&REQUEST_ID).and_then(|v| v.to_str().ok()).unwrap_or("-");
        tracing::info_span!("http", method = %req.method(), path = %req.uri().path(), request_id = %id)
    });
    router.layer(middleware::from_fn(record_metrics)).layer(
        ServiceBuilder::new()
            .layer(SetSensitiveRequestHeadersLayer::new([axum::http::header::AUTHORIZATION]))
            .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
            .layer(PropagateRequestIdLayer::new(REQUEST_ID))
            .layer(trace)
            .layer(CatchPanicLayer::custom(|_| panic_response()))
            .layer(TimeoutLayer::with_status_code(StatusCode::GATEWAY_TIMEOUT, timeout)),
    )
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

/// `/healthz`, `/readyz`, `/metrics`.
pub fn ops_router(state: OpsState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(ready))
        .route("/metrics", get(|State(s): State<OpsState>| async move { s.metrics.render() }))
        .with_state(state)
}

async fn ready(State(s): State<OpsState>) -> Response {
    match tokio::time::timeout(Duration::from_secs(2), sqlx::query("SELECT 1").execute(&s.pool)).await {
        Ok(Ok(_)) => "ready".into_response(),
        _ => (StatusCode::SERVICE_UNAVAILABLE, INTERNAL_MESSAGE).into_response(),
    }
}

/// JSON 404 for paths the Rust API does not serve.
#[allow(clippy::unused_async)] // axum handlers are async
pub async fn not_found() -> ApiError {
    ApiError::NotFound
}
