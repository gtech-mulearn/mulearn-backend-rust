//! `mulearn-api`: the μLearn Rust API server.
//!
//! Serves the routes migrated from Django (leaderboard, profile, auth
//! proxies) behind the same nginx, on the same MySQL, with the same JSON
//! envelope. Unknown paths get a JSON 404; nginx only sends migrated routes.
//! Everything but process setup and OS signals lives in the library.
#![forbid(unsafe_code)]

use platform::config::Settings;
use platform::{Core, db, telemetry};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    telemetry::init_tracing();
    let metrics = telemetry::init_metrics()?;
    let settings = Settings::from_env()?;
    let listener = TcpListener::bind(settings.bind).await?;
    let pool = db::connect(&settings).await?;
    let core = Core::new(settings, pool).await?;
    server::serve(listener, core, metrics, shutdown()).await
}

/// Resolves on SIGINT or SIGTERM; in-flight requests then finish.
async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = term => {}
    }
    tracing::info!("shutdown signal received; draining");
}
