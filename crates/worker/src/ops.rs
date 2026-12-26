//! `/healthz`, `/readyz` and `/metrics` on `MULEARN_RS_WORKER_ADDR`, with
//! the API's Prometheus exporter ([`platform::telemetry::init_metrics`]).
//!
//! | Metric | Kind | Labels |
//! |---|---|---|
//! | `mulearn_worker_jobs_total` | counter | `task`, `outcome`: `processed`, `failed`, `retried`, `dropped`, `held` |
//! | `mulearn_worker_dropped_total` | counter | `task`, `reason` ([`crate::message::Refusal::reason`], `unknown_task`, `bad_args`, `expired`, `running`) |
//! | `mulearn_worker_job_seconds` | histogram | `task` |
//! | `mulearn_worker_queue_length`, `mulearn_worker_due_entries`, `mulearn_worker_in_flight` | gauges | |
//! | `mulearn_worker_scheduler_leader` | gauge | 1 while this instance holds the scheduler lock |
//! | `mulearn_worker_scheduled_total` | counter | `task`: slots queued |
//!
//! The `task` label is a registered name, or `unknown` for a message whose
//! name is not registered: names from the broker never become labels.

use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use metrics_exporter_prometheus::PrometheusHandle;
use redis::aio::ConnectionManager;
use sqlx::MySqlPool;

/// The `task` label of a message no handler serves.
pub const UNKNOWN: &str = "unknown";

/// What a message came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The handler finished.
    Processed,
    /// The handler failed and no retry is left (or none can help).
    Failed,
    /// The handler failed; the next attempt is a due entry.
    Retried,
    /// Refused or skipped without running.
    Dropped,
    /// Moved to the due entries until its eta.
    Held,
}

impl Outcome {
    /// The `outcome` label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Processed => "processed",
            Self::Failed => "failed",
            Self::Retried => "retried",
            Self::Dropped => "dropped",
            Self::Held => "held",
        }
    }
}

/// Counts one message's outcome.
pub fn outcome(task: &'static str, outcome: Outcome) {
    metrics::counter!("mulearn_worker_jobs_total", "task" => task, "outcome" => outcome.label()).increment(1);
}

/// Counts one dropped message and why.
pub fn dropped(task: &'static str, reason: &'static str) {
    outcome(task, Outcome::Dropped);
    metrics::counter!("mulearn_worker_dropped_total", "task" => task, "reason" => reason).increment(1);
}

/// Records how long one run took.
pub fn job_seconds(task: &'static str, elapsed: Duration) {
    metrics::histogram!("mulearn_worker_job_seconds", "task" => task).record(elapsed.as_secs_f64());
}

/// Sets the queue gauges.
pub fn gauges(waiting: u64, due: u64, running: u64) {
    metrics::gauge!("mulearn_worker_queue_length").set(waiting as f64);
    metrics::gauge!("mulearn_worker_due_entries").set(due as f64);
    metrics::gauge!("mulearn_worker_in_flight").set(running as f64);
}

/// Sets the leader gauge.
pub fn leader(held: bool) {
    metrics::gauge!("mulearn_worker_scheduler_leader").set(if held { 1.0 } else { 0.0 });
}

/// Counts one scheduled slot queued.
pub fn scheduled(task: &'static str) {
    metrics::counter!("mulearn_worker_scheduled_total", "task" => task).increment(1);
}

/// What the probes check.
#[derive(Clone)]
pub struct OpsState {
    /// MySQL.
    pub pool: MySqlPool,
    /// The broker.
    pub redis: ConnectionManager,
    /// Renders `/metrics`.
    pub metrics: PrometheusHandle,
}

/// The three routes, each with a request id. For the load balancer and
/// Prometheus only: never routed from the internet.
pub fn router(state: OpsState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(ready))
        .route("/metrics", get(|State(s): State<OpsState>| async move { s.metrics.render() }))
        .with_state(state)
        .layer(axum::middleware::from_fn(platform::request_id::middleware))
}

/// `ready` when MySQL and the broker both answer within 2 s, else 503.
async fn ready(State(s): State<OpsState>) -> Response {
    let mut redis = s.redis.clone();
    let checks = async {
        sqlx::query("SELECT 1").execute(&s.pool).await.ok()?;
        redis::cmd("PING").query_async::<String>(&mut redis).await.ok()
    };
    match tokio::time::timeout(Duration::from_secs(2), checks).await {
        Ok(Some(_)) => "ready".into_response(),
        _ => (StatusCode::SERVICE_UNAVAILABLE, "not ready").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt as _;
    use metrics_exporter_prometheus::PrometheusBuilder;
    use tower::ServiceExt as _;

    use super::*;

    #[test]
    fn outcomes_are_counted_under_their_labels() {
        let recorder = PrometheusBuilder::new().build_recorder();
        let handle = recorder.handle();
        metrics::with_local_recorder(&recorder, || {
            outcome("worker_test.echo", Outcome::Processed);
            dropped(UNKNOWN, "unknown_task");
            gauges(3, 2, 1);
            leader(true);
            scheduled("worker_test.tick");
        });
        let text = handle.render();
        for line in [
            r#"mulearn_worker_jobs_total{task="worker_test.echo",outcome="processed"} 1"#,
            r#"mulearn_worker_jobs_total{task="unknown",outcome="dropped"} 1"#,
            r#"mulearn_worker_dropped_total{task="unknown",reason="unknown_task"} 1"#,
            "mulearn_worker_queue_length 3",
            "mulearn_worker_due_entries 2",
            "mulearn_worker_in_flight 1",
            "mulearn_worker_scheduler_leader 1",
            r#"mulearn_worker_scheduled_total{task="worker_test.tick"} 1"#,
        ] {
            assert!(text.contains(line), "{line} missing from\n{text}");
        }
    }

    #[test]
    fn outcome_labels() {
        let all = [Outcome::Processed, Outcome::Failed, Outcome::Retried, Outcome::Dropped, Outcome::Held];
        assert_eq!(all.map(Outcome::label), ["processed", "failed", "retried", "dropped", "held"]);
    }

    #[tokio::test]
    async fn probes_answer() {
        let Some(env) = crate::testing::Env::new().await else { return };
        let metrics = PrometheusBuilder::new().build_recorder().handle();
        let app = router(OpsState { pool: env.core.pool.clone(), redis: env.redis.clone(), metrics });
        for (path, body) in [("/healthz", "ok"), ("/readyz", "ready")] {
            let res = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            assert!(res.headers().contains_key("x-request-id"), "{path}");
            assert_eq!(res.into_body().collect().await.unwrap().to_bytes(), body.as_bytes());
        }
        let res = app.oneshot(Request::get("/metrics").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        env.cleanup().await;
    }

    #[tokio::test]
    async fn readyz_is_503_without_mysql() {
        let Some(env) = crate::testing::Env::new().await else { return };
        let metrics = PrometheusBuilder::new().build_recorder().handle();
        let pool = env.core.pool.clone();
        pool.close().await;
        let app = router(OpsState { pool, redis: env.redis.clone(), metrics });
        let res = app.oneshot(Request::get("/readyz").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        env.cleanup().await;
    }

    #[tokio::test]
    async fn readyz_is_503_when_the_broker_does_not_answer() {
        let Some(env) = crate::testing::Env::new().await else { return };
        let metrics = PrometheusBuilder::new().build_recorder().handle();
        let failing = crate::run::connect(&failing_redis().await, Duration::from_secs(1)).await.unwrap();
        let app = router(OpsState { pool: env.core.pool.clone(), redis: failing, metrics });
        let res = app.oneshot(Request::get("/readyz").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    /// A local server that answers every Redis command with an error.
    async fn failing_redis() -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("redis://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut buf, mut chunk) = (Vec::new(), [0u8; 1024]);
                    while let Ok(n @ 1..) = socket.read(&mut chunk).await {
                        buf.extend_from_slice(&chunk[..n]);
                        while let Some(used) = command_len(&buf) {
                            buf.drain(..used);
                            let _ = socket.write_all(b"-ERR down\r\n").await;
                        }
                    }
                });
            }
        });
        url
    }

    /// The length of the first whole RESP command in `buf`.
    fn command_len(buf: &[u8]) -> Option<usize> {
        let number = |from: usize| -> Option<(usize, usize)> {
            let end = from + buf.get(from..)?.windows(2).position(|w| w == b"\r\n")?;
            Some((std::str::from_utf8(buf.get(from + 1..end)?).ok()?.parse().ok()?, end + 2))
        };
        let (parts, mut at) = number(0)?;
        for _ in 0..parts {
            let (len, start) = number(at)?;
            at = start + len + 2;
        }
        (at <= buf.len()).then_some(at)
    }

    #[test]
    fn whole_commands_are_measured() {
        let ping = b"*1\r\n$4\r\nPING\r\n";
        assert_eq!(command_len(ping), Some(ping.len()));
        assert_eq!(command_len(&ping[..ping.len() - 1]), None);
        assert_eq!(command_len(b"*2\r\n$3\r\nGET\r\n"), None);
    }
}
