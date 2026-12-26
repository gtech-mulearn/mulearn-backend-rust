//! Settings of the `mulearn-worker` binary (wave 5c), read beside
//! [`super::Settings`], which the worker also loads for the database, the
//! Celery broker (`MULEARN_RS_CELERY_BROKER`, or Redis database 2) and the
//! shared services its jobs call.

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Result, bail};

use super::Vars;
use crate::celery::RUST_QUEUE;

/// What `mulearn-worker` reads on top of [`super::Settings`].
#[derive(Debug, Clone)]
pub struct WorkerSettings {
    /// Where `/healthz`, `/readyz` and `/metrics` are served
    /// (`MULEARN_RS_WORKER_ADDR`, default `127.0.0.1:9201`).
    pub addr: SocketAddr,
    /// This instance's name (`MULEARN_RS_WORKER_NAME`, default `main`). Its
    /// in-flight messages wait in `<queue>:processing:<name>` and are
    /// returned to the queue when an instance of that name starts, so the
    /// name must stay the same across restarts and differ between instances.
    pub name: String,
    /// The list consumed (`MULEARN_RS_WORKER_QUEUE`, default
    /// [`RUST_QUEUE`]). Producers always write [`RUST_QUEUE`]; only tests
    /// change it.
    pub queue: String,
    /// Handlers that run at once (`MULEARN_RS_WORKER_CONCURRENCY`, default
    /// 4, at least 1).
    pub concurrency: usize,
    /// How long a stop waits for running handlers before it returns their
    /// messages to the queue (`MULEARN_RS_WORKER_DRAIN_SECS`, default 25).
    pub drain: Duration,
    /// Whether this instance competes for the scheduler's leader lock
    /// (`MULEARN_RS_WORKER_SCHEDULER`, default true).
    pub scheduler: bool,
    /// The scheduled jobs this instance's scheduler starts, by task name
    /// (`MULEARN_RS_WORKER_SCHEDULE`, a comma list, default none): a job
    /// moves from Celery beat by leaving `CELERY_BEAT_SCHEDULE` and joining
    /// this list in the same deploy. The worker refuses to start when a
    /// name is not one of its scheduled jobs.
    pub schedule: Vec<String>,
}

impl WorkerSettings {
    /// Reads the process environment. Call it after
    /// [`super::Settings::from_env`], which loads `MULEARN_RS_ENV_FILE`.
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads every worker setting through `get`.
    ///
    /// ```
    /// let vars = std::collections::HashMap::from([("MULEARN_RS_WORKER_CONCURRENCY", "8")]);
    /// let w = platform::config::worker::WorkerSettings::from_lookup(|k| vars.get(k).map(|v| (*v).to_owned())).unwrap();
    /// assert_eq!((w.name.as_str(), w.queue.as_str(), w.concurrency), ("main", "mulearn-rs", 8));
    /// ```
    ///
    /// # Errors
    /// A number or flag does not parse, or the name or queue is not 1 to
    /// 64 characters from `A-Z a-z 0-9 - _ .`.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let v = Vars(get);
        let name = v.var_or("MULEARN_RS_WORKER_NAME", "main");
        let queue = v.var_or("MULEARN_RS_WORKER_QUEUE", RUST_QUEUE);
        for (setting, value) in [("MULEARN_RS_WORKER_NAME", &name), ("MULEARN_RS_WORKER_QUEUE", &queue)] {
            if !is_key_part(value) {
                bail!("{setting}: 1 to 64 characters from A-Z a-z 0-9 - _ .");
            }
        }
        Ok(Self {
            addr: v.parse_or("MULEARN_RS_WORKER_ADDR", SocketAddr::from(([127, 0, 0, 1], 9201)))?,
            name,
            queue,
            concurrency: v.parse_or::<usize>("MULEARN_RS_WORKER_CONCURRENCY", 4)?.max(1),
            drain: Duration::from_secs(v.parse_or("MULEARN_RS_WORKER_DRAIN_SECS", 25)?),
            scheduler: v.decouple_bool("MULEARN_RS_WORKER_SCHEDULER", true)?,
            schedule: names(&v.var_or("MULEARN_RS_WORKER_SCHEDULE", "")),
        })
    }
}

/// The names of a comma list, trimmed, empty items left out.
///
/// ```
/// use platform::config::worker::names;
/// assert_eq!(names(" a.b , ,c "), ["a.b", "c"]);
/// assert!(names("").is_empty() && names(" , ").is_empty());
/// ```
pub fn names(list: &str) -> Vec<String> {
    list.split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned).collect()
}

/// Whether `value` can name a worker or a queue: it becomes part of Redis
/// keys and log lines.
///
/// ```
/// use platform::config::worker::is_key_part;
/// assert!(is_key_part("mulearn-rs") && is_key_part("pod1.worker_2"));
/// assert!(!is_key_part("") && !is_key_part("a b") && !is_key_part("a:b") && !is_key_part(&"x".repeat(65)));
/// ```
pub fn is_key_part(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> Result<WorkerSettings> {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        WorkerSettings::from_lookup(|k| map.get(k).map(|v| (*v).to_owned()))
    }

    #[test]
    fn defaults() {
        let w = settings(&[]).unwrap();
        assert_eq!(w.addr, SocketAddr::from(([127, 0, 0, 1], 9201)));
        assert_eq!((w.name.as_str(), w.queue.as_str()), ("main", RUST_QUEUE));
        assert_eq!((w.concurrency, w.drain, w.scheduler), (4, Duration::from_secs(25), true));
        assert!(w.schedule.is_empty(), "no scheduled job moves until it is named");
    }

    #[test]
    fn overrides() {
        let w = settings(&[
            ("MULEARN_RS_WORKER_ADDR", "0.0.0.0:9000"),
            ("MULEARN_RS_WORKER_NAME", "pod1"),
            ("MULEARN_RS_WORKER_QUEUE", "test-q"),
            ("MULEARN_RS_WORKER_CONCURRENCY", "0"),
            ("MULEARN_RS_WORKER_DRAIN_SECS", "3"),
            ("MULEARN_RS_WORKER_SCHEDULER", "false"),
            ("MULEARN_RS_WORKER_SCHEDULE", "mu_celery.a.b, mu_celery.c.d"),
        ])
        .unwrap();
        assert_eq!(w.schedule, ["mu_celery.a.b", "mu_celery.c.d"]);
        assert_eq!(w.addr, SocketAddr::from(([0, 0, 0, 0], 9000)));
        assert_eq!((w.name.as_str(), w.queue.as_str()), ("pod1", "test-q"));
        assert_eq!(
            (w.concurrency, w.drain, w.scheduler),
            (1, Duration::from_secs(3), false),
            "concurrency is at least 1"
        );
    }

    #[test]
    fn refused_values() {
        for bad in [
            ("MULEARN_RS_WORKER_NAME", "has space"),
            ("MULEARN_RS_WORKER_NAME", ""),
            ("MULEARN_RS_WORKER_QUEUE", "a:b"),
            ("MULEARN_RS_WORKER_CONCURRENCY", "many"),
            ("MULEARN_RS_WORKER_DRAIN_SECS", "-1"),
            ("MULEARN_RS_WORKER_SCHEDULER", "maybe"),
            ("MULEARN_RS_WORKER_ADDR", "nowhere"),
        ] {
            assert!(settings(&[bad]).is_err(), "{bad:?} accepted");
        }
    }
}
