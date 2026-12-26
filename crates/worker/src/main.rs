//! `mulearn-worker`: runs μLearn's background jobs from the Celery broker's
//! `mulearn-rs` list and starts the scheduled ones (wave 5c).
//!
//! It reads the API's settings (`MULEARN_RS_ENV_FILE`, the database, the
//! broker) and its own (`MULEARN_RS_WORKER_*`), serves `/healthz`,
//! `/readyz` and `/metrics` on `MULEARN_RS_WORKER_ADDR`, and drains on
//! SIGTERM or SIGINT. Everything but process setup lives in the library.
#![forbid(unsafe_code)]

use platform::config::Settings;
use platform::config::worker::WorkerSettings;
use platform::{Core, db, telemetry};
use tokio::net::TcpListener;
use worker::run::{Options, run};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    telemetry::init_tracing();
    let metrics = telemetry::init_metrics()?;
    let settings = Settings::from_env()?;
    let worker_settings = WorkerSettings::from_env()?;
    let listener = TcpListener::bind(worker_settings.addr).await?;
    let pool = db::connect(&settings).await?;
    let core = Core::new(settings, pool).await?;
    let options = Options::from_settings(&worker_settings);
    let registry = worker::jobs::registry()?;
    run(core, options, registry, worker::jobs::SCHEDULE, listener, metrics, worker::stop::signal()).await
}
