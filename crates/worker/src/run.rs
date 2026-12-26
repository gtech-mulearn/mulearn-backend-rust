//! One worker instance, every loop wired together: the consumer, the due
//! entry mover, the scheduler and the probes, started together and stopped
//! together.

use std::time::Duration;

use anyhow::Context as _;
use metrics_exporter_prometheus::PrometheusHandle;
use platform::Core;
use platform::config::worker::WorkerSettings;
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use tokio::net::TcpListener;

use crate::Clock;
use crate::consumer::{Consumer, POLL_SECS};
use crate::due::{self, Mover};
use crate::lock;
use crate::ops::{self, OpsState};
use crate::queue::{Keys, Queue};
use crate::registry::Registry;
use crate::schedule::Entry;
use crate::scheduler::{self, Scheduler};
use crate::stop;

/// How one instance runs.
#[derive(Clone)]
pub struct Options {
    /// The list consumed.
    pub queue: String,
    /// The instance's name.
    pub name: String,
    /// Handlers that run at once.
    pub concurrency: usize,
    /// How long a stop waits for running handlers.
    pub drain: Duration,
    /// Whether this instance competes for the scheduler lock.
    pub scheduler: bool,
    /// The scheduler lock's name.
    pub lock: String,
    /// Prefix of the scheduler's keys.
    pub sched_prefix: String,
    /// The scheduler's tick.
    pub tick: Duration,
    /// The pause between two tries to lead.
    pub leader_retry: Duration,
    /// The mover's pause.
    pub mover_every: Duration,
    /// The time.
    pub clock: Clock,
}

impl Options {
    /// The production options for `settings`.
    pub fn from_settings(settings: &WorkerSettings) -> Self {
        Self {
            queue: settings.queue.clone(),
            name: settings.name.clone(),
            concurrency: settings.concurrency,
            drain: settings.drain,
            scheduler: settings.scheduler,
            lock: lock::SCHEDULER.to_owned(),
            sched_prefix: String::new(),
            tick: scheduler::TICK,
            leader_retry: scheduler::RETRY,
            mover_every: due::EVERY,
            clock: crate::system_clock(),
        }
    }
}

/// A broker connection whose commands time out after `response`.
pub async fn connect(url: &str, response: Duration) -> redis::RedisResult<ConnectionManager> {
    let config = ConnectionManagerConfig::new().set_response_timeout(Some(response));
    ConnectionManager::new_with_config(redis::Client::open(url)?, config).await
}

/// Runs one instance until `shutdown` resolves (or the consumer fails),
/// then stops every loop and drains.
///
/// # Errors
/// The schedule names a task the registry does not serve (W5-CEL-6), no
/// broker is configured or reachable, or the consumer fails.
pub async fn run(
    core: Core,
    options: Options,
    registry: Registry,
    schedule: &[Entry],
    listener: TcpListener,
    metrics: PrometheusHandle,
    shutdown: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    registry.check(schedule)?;
    let url =
        core.settings.celery_broker_redis.clone().context("no broker: set MULEARN_RS_CELERY_BROKER or REDIS_*")?;
    let redis = connect(&url, Duration::from_secs(2)).await.context("broker unreachable")?;
    let blocking = connect(&url, Duration::from_secs_f64(POLL_SECS + 5.0)).await.context("broker unreachable")?;
    let queue = Queue::new(redis.clone(), Keys::new(&options.queue, &options.name));
    tracing::info!(
        tasks = ?registry.names(),
        scheduled = schedule.len(),
        queue = %options.queue,
        name = %options.name,
        addr = %listener.local_addr()?,
        "mulearn-worker serving"
    );
    let (trigger, stop) = stop::channel();
    let probes = ops::router(OpsState { pool: core.pool.clone(), redis: redis.clone(), metrics });
    let mut until_stop = stop.clone();
    let ops_task = tokio::spawn(async move {
        axum::serve(listener, probes).with_graceful_shutdown(async move { until_stop.wait().await }).await
    });
    let mover = Mover { queue: queue.clone(), clock: options.clock.clone(), every: options.mover_every };
    let mover_task = tokio::spawn(mover.run(stop.clone()));
    let scheduler_task = (options.scheduler && !schedule.is_empty()).then(|| {
        let scheduler = Scheduler {
            entries: schedule.to_vec(),
            redis,
            pool: core.pool.clone(),
            queue: options.queue.clone(),
            name: options.name.clone(),
            lock: options.lock.clone(),
            prefix: options.sched_prefix.clone(),
            tick: options.tick,
            retry: options.leader_retry,
            clock: options.clock.clone(),
        };
        tokio::spawn(scheduler.run(stop.clone()))
    });
    let pool = core.pool.clone();
    let consumer = Consumer {
        registry: std::sync::Arc::new(registry),
        queue,
        blocking,
        core,
        concurrency: options.concurrency,
        drain: options.drain,
        clock: options.clock,
    };
    let mut consumer_task = tokio::spawn(consumer.run(stop));
    let early = tokio::select! {
        () = shutdown => None,
        ended = &mut consumer_task => Some(ended),
    };
    trigger.raise();
    let consumed = match early {
        Some(ended) => ended,
        None => consumer_task.await,
    };
    let _ = mover_task.await;
    if let Some(task) = scheduler_task {
        let _ = task.await;
    }
    let served = ops_task.await;
    pool.close().await;
    tracing::info!("mulearn-worker stopped");
    consumed.context("consumer task")??;
    served.context("probe server task")?.context("probe server")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use metrics_exporter_prometheus::PrometheusBuilder;
    use serde_json::json;

    use super::*;
    use crate::test_jobs::{Echo, Log};
    use crate::testing::{Env, call, eventually};

    #[test]
    fn production_options_follow_the_settings() {
        let w = WorkerSettings::from_lookup(|k| (k == "MULEARN_RS_WORKER_NAME").then(|| "pod1".to_owned())).unwrap();
        let o = Options::from_settings(&w);
        assert_eq!(
            (o.queue.as_str(), o.name.as_str(), o.lock.as_str(), o.sched_prefix.as_str()),
            ("mulearn-rs", "pod1", lock::SCHEDULER, "")
        );
        assert_eq!((o.concurrency, o.drain, o.scheduler), (4, Duration::from_secs(25), true));
        assert_eq!((o.tick, o.leader_retry, o.mover_every), (scheduler::TICK, scheduler::RETRY, due::EVERY));
    }

    #[tokio::test]
    async fn a_schedule_naming_an_unserved_task_stops_the_start() {
        let Some(env) = Env::new().await else { return };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let schedule = [Entry { job: "worker_test.nobody", every: crate::schedule::Every::Minutes(5) }];
        let metrics = PrometheusBuilder::new().build_recorder().handle();
        let err = run(env.core.clone(), env.options("w"), Registry::default(), &schedule, listener, metrics, async {})
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "scheduled task worker_test.nobody is not registered");
        env.cleanup().await;
    }

    #[tokio::test]
    async fn an_instance_serves_until_its_shutdown() {
        let Some(env) = Env::new().await else { return };
        let log = Log::default();
        let mut registry = Registry::default();
        registry.add(Echo(log.clone())).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let metrics = PrometheusBuilder::new().build_recorder().handle();
        let (trigger, mut stop) = stop::channel();
        let instance =
            tokio::spawn(run(env.core.clone(), env.options("w"), registry, &[], listener, metrics, async move {
                stop.wait().await;
            }));
        env.push(&call("worker_test.echo", json!(["a", {"n": 1, "s": "x"}, []]), json!({}))).await;
        assert!(eventually(|| log.count("echo a 1 x [] false") == 1, 5).await, "{:?}", log.all());
        let health = reqwest::get(format!("http://{addr}/healthz")).await.unwrap();
        assert_eq!(health.text().await.unwrap(), "ok");
        trigger.raise();
        tokio::time::timeout(Duration::from_secs(10), instance).await.unwrap().unwrap().unwrap();
        assert!(reqwest::get(format!("http://{addr}/healthz")).await.is_err(), "probes stopped");
        env.cleanup().await;
    }
}
