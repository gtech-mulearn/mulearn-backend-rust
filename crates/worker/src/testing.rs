//! Test support: a [`Core`] on the local services, keys under a prefix of
//! the test's own, consumers and messages.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use platform::Core;
use platform::celery::{Task, message};
use platform::config::Settings;
use redis::aio::ConnectionManager;
use serde_json::{Map, Value};

use crate::consumer::{Consumer, POLL_SECS};
use crate::queue::{Keys, Queue};
use crate::registry::Registry;
use crate::run::{Options, connect};
use crate::test_env::{REDIS, vars};

/// One test's services. Every key it writes starts with `prefix`.
pub struct Env {
    pub core: Core,
    pub redis: ConnectionManager,
    pub prefix: String,
}

impl Env {
    /// `None` (test skipped) unless `MULEARN_RS_TEST_ENV_FILE` is set.
    pub async fn new() -> Option<Self> {
        let vars = vars()?;
        let settings = Settings::from_lookup(|k| vars.get(k).cloned()).unwrap();
        let pool = platform::db::connect(&settings).await.unwrap();
        let core = Core::new(settings, pool).await.unwrap();
        let redis = connect(REDIS, Duration::from_secs(2)).await.expect("the bench Redis on 6390");
        Some(Self { core, redis, prefix: format!("wtest-{}", uuid::Uuid::new_v4().simple()) })
    }

    /// The keys of instance `worker` on this test's queue (named `prefix`).
    pub fn keys(&self, worker: &str) -> Keys {
        Keys::new(&self.prefix, worker)
    }

    /// The list operations of instance `worker`.
    pub fn queue(&self, worker: &str) -> Queue {
        Queue::new(self.redis.clone(), self.keys(worker))
    }

    /// A consumer for instance `worker`: 4 at once, 5 s to drain.
    pub async fn consumer(&self, registry: Registry, worker: &str) -> Consumer {
        let blocking = connect(REDIS, Duration::from_secs_f64(POLL_SECS + 5.0)).await.unwrap();
        Consumer {
            registry: Arc::new(registry),
            queue: self.queue(worker),
            blocking,
            core: self.core.clone(),
            concurrency: 4,
            drain: Duration::from_secs(5),
            clock: crate::system_clock(),
        }
    }

    /// Options for a whole instance named `worker` on this test's keys,
    /// with short pauses.
    pub fn options(&self, worker: &str) -> Options {
        Options {
            queue: self.prefix.clone(),
            name: worker.to_owned(),
            concurrency: 4,
            drain: Duration::from_secs(5),
            scheduler: true,
            lock: format!("{}-lock", self.prefix),
            sched_prefix: format!("{}:", self.prefix),
            tick: Duration::from_millis(20),
            leader_retry: Duration::from_millis(20),
            mover_every: Duration::from_millis(50),
            clock: crate::system_clock(),
        }
    }

    /// Pushes `raw` as a producer does.
    pub async fn push(&self, raw: &str) {
        let mut conn = self.redis.clone();
        redis::cmd("LPUSH").arg(&self.prefix).arg(raw).query_async::<i64>(&mut conn).await.unwrap();
    }

    /// The length of a list or sorted set.
    pub async fn len(&self, key: &str) -> u64 {
        let mut conn = self.redis.clone();
        let kind: String = redis::cmd("TYPE").arg(key).query_async(&mut conn).await.unwrap();
        let cmd = if kind == "zset" { "ZCARD" } else { "LLEN" };
        redis::cmd(cmd).arg(key).query_async(&mut conn).await.unwrap()
    }

    /// Deletes every key under the prefix.
    pub async fn cleanup(&self) {
        let mut conn = self.redis.clone();
        let keys: Vec<String> =
            redis::cmd("KEYS").arg(format!("{}*", self.prefix)).query_async(&mut conn).await.unwrap_or_default();
        if !keys.is_empty() {
            let _: redis::RedisResult<i64> = redis::cmd("DEL").arg(&keys).query_async(&mut conn).await;
        }
    }
}

/// The message of `task(*args, **kwargs)`, as `platform::celery` writes it.
pub fn call(task: &'static str, args: Value, kwargs: Value) -> String {
    let Value::Array(args) = args else { panic!("args must be an array") };
    let Value::Object(kwargs) = kwargs else { panic!("kwargs must be an object") };
    let task = Task { kwargs: kwargs.into_iter().collect::<Map<_, _>>(), ..Task::new(task, args) };
    message(&task, &uuid::Uuid::new_v4().to_string(), "gen1@test").to_string()
}

/// Polls `check` every 20 ms for up to `secs` seconds.
pub async fn eventually(mut check: impl FnMut() -> bool, secs: u64) -> bool {
    for _ in 0..secs * 50 {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    check()
}

/// Every log line the tests write, at `info`.
#[derive(Clone, Default)]
pub struct Lines(Arc<Mutex<Vec<u8>>>);

impl Lines {
    /// The lines of the whole test binary, through one global subscriber.
    /// A scoped one (`set_default`) misses callsites that other test
    /// threads registered while it was the only subscriber.
    pub fn global() -> &'static Lines {
        static LINES: OnceLock<Lines> = OnceLock::new();
        let lines = LINES.get_or_init(|| {
            let lines = Lines::default();
            let writer = lines.clone();
            let subscriber = tracing_subscriber::fmt().with_writer(move || writer.clone()).with_ansi(false).finish();
            tracing::subscriber::set_global_default(subscriber).expect("the only global subscriber of the tests");
            lines
        });
        tracing::callsite::rebuild_interest_cache();
        lines
    }

    /// Everything written so far.
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl std::io::Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
