//! `mulearn-worker`: runs μLearn's background jobs from the Celery broker's
//! `mulearn-rs` list and starts the scheduled ones (wave 5c).
//!
//! It reads the API's settings (`MULEARN_RS_ENV_FILE`, the database, the
//! broker) and its own (`MULEARN_RS_WORKER_*`), serves `/healthz`,
//! `/readyz` and `/metrics` on `MULEARN_RS_WORKER_ADDR`, and drains on
//! SIGTERM or SIGINT. `mulearn-worker run <job> [--dry-run]` runs one
//! scheduled job once and exits. Everything but process setup lives in the
//! library.
#![forbid(unsafe_code)]

use platform::config::Settings;
use platform::config::worker::WorkerSettings;
use platform::{Core, db, telemetry};
use tokio::net::TcpListener;
use worker::cli::{Command, report};
use worker::run::{Options, run};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    telemetry::init_tracing();
    let command = Command::parse(std::env::args().skip(1))?;
    let settings = Settings::from_env()?;
    let worker_settings = WorkerSettings::from_env()?;
    if let Command::Once { job, mode } = command {
        let pool = db::connect(&settings).await?;
        let core = Core::new(settings, pool).await?;
        let counts = worker::jobs::once(&core, &job, mode).await?;
        println!("{}", report(&job, mode, &counts));
        return Ok(());
    }
    let schedule = worker::jobs::enabled(&worker_settings.schedule)?;
    let metrics = telemetry::init_metrics()?;
    let listener = TcpListener::bind(worker_settings.addr).await?;
    let pool = db::connect(&settings).await?;
    let core = Core::new(settings, pool).await?;
    let options = Options::from_settings(&worker_settings);
    let registry = worker::jobs::registry()?;
    run(core, options, registry, &schedule, listener, metrics, worker::stop::signal()).await
}
