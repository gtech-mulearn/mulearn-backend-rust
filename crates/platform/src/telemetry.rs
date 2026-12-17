//! Logs and metrics.
//!
//! Logs go to stdout (JSON when `MULEARN_RS_LOG_FORMAT=json`, the production
//! setting) and are filtered by `RUST_LOG` (default `info`). Metrics use the
//! Prometheus text format at `/metrics`.

use metrics_exporter_prometheus::{PrometheusBuilder, PrometheusHandle};
use tracing_subscriber::EnvFilter;

/// Installs the global tracing subscriber from `RUST_LOG` and
/// `MULEARN_RS_LOG_FORMAT`. Later calls in the same process do nothing.
pub fn init_tracing() {
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_owned());
    let json = std::env::var("MULEARN_RS_LOG_FORMAT").is_ok_and(|v| v == "json");
    init_tracing_with(&filter, json);
}

/// [`init_tracing`] with an explicit filter and format; returns false when a
/// subscriber was already installed.
pub fn init_tracing_with(filter: &str, json: bool) -> bool {
    let filter = EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_target(false);
    let result = if json { builder.json().flatten_event(true).try_init() } else { builder.compact().try_init() };
    result.is_ok()
}

/// Installs the Prometheus recorder and returns the handle that renders it.
pub fn init_metrics() -> anyhow::Result<PrometheusHandle> {
    let handle = PrometheusBuilder::new()
        .set_buckets(&[0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0])?
        .install_recorder()?;
    Ok(handle)
}
