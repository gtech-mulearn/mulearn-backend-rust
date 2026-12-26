//! The stop signal both binaries wait for.
//!
//! `mulearn-api` stops accepting connections and lets in-flight requests
//! finish; `mulearn-worker` takes no new message and lets running jobs reach
//! their deadline. Both start that drain when [`signal`] resolves. The
//! worker's binary test (`crates/worker/tests/binary.rs`) sends SIGTERM to
//! the real process and checks the drain.

/// Resolves on SIGINT (Ctrl-C) or, on Unix, SIGTERM.
pub async fn signal() {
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
    tracing::info!("stop signal received; draining");
}
