//! Django's cache (Redis db 1, django-redis keys `:1:{name}`).
//!
//! Rust uses it only to make Django's copies stale after Rust writes the data
//! behind them: Django's signals and view code never see those writes. Every
//! call is best effort with a short deadline, so a cache outage never fails a
//! committed write (W1-B7); Django's own expiry bounds the staleness then.

use std::time::Duration;

use redis::aio::ConnectionManager;

/// How long one call waits for Redis.
pub const TIMEOUT: Duration = Duration::from_millis(100);

/// Increments a version key only when Django has created it, as Django's
/// `cache.incr` callers do (a missing version is rebuilt on its next read).
const BUMP_EXISTING: &str =
    "if redis.call('EXISTS', KEYS[1]) == 1 then return redis.call('INCR', KEYS[1]) end return 0";

/// Django's IG-list version key (`utils/ig_members.py` `IG_LIST_VERSION_KEY`):
/// its cached IG lists are keyed by this version.
pub const IG_LIST_VERSION: &str = "ig:list:version";

/// A handle on Django's cache, or none when it is not configured or was
/// unreachable at startup. Cheap to clone.
#[derive(Clone, Default)]
pub struct DjangoCache(Option<ConnectionManager>);

impl std::fmt::Debug for DjangoCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("DjangoCache").field(&self.0.is_some()).finish()
    }
}

impl DjangoCache {
    /// Connects to `url`. An unreachable cache is logged and left out; a
    /// malformed URL is an error.
    pub async fn connect(url: Option<&str>) -> anyhow::Result<Self> {
        let Some(url) = url else { return Ok(Self::default()) };
        let client = redis::Client::open(url)?;
        match ConnectionManager::new(client).await {
            Ok(conn) => Ok(Self(Some(conn))),
            Err(err) => {
                tracing::warn!(error = %err, "Django cache unreachable; cross-system invalidation disabled");
                Ok(Self::default())
            }
        }
    }

    /// The connection, for tests that inspect Django's keys.
    pub fn connection(&self) -> Option<ConnectionManager> {
        self.0.clone()
    }

    /// The Redis key Django stores `name` under (cache version 1).
    ///
    /// ```
    /// assert_eq!(platform::django_cache::DjangoCache::key("ig:list:version"), ":1:ig:list:version");
    /// ```
    pub fn key(name: &str) -> String {
        format!(":1:{name}")
    }

    /// `cache.delete(name)` for each name.
    pub async fn delete(&self, names: &[&str]) {
        let mut cmd = redis::cmd("DEL");
        for name in names {
            cmd.arg(Self::key(name));
        }
        self.run("delete", &cmd).await;
    }

    /// `cache.get(name)` for a value django-redis stored as a plain integer;
    /// `None` when it is absent, not an integer, or the cache fails. Made on
    /// hot paths, so a failure is logged at debug level only.
    pub async fn get_int(&self, op: &'static str, name: &str) -> Option<i64> {
        let cmd = redis::cmd("GET").arg(Self::key(name)).to_owned();
        let raw = self.query::<Option<String>>(op, &cmd, Level::Debug).await.flatten();
        raw.and_then(|v| v.parse().ok())
    }

    /// `cache.set(name, value, ttl)` for an integer, stored the way
    /// django-redis stores one (plain text), so Django reads it back.
    pub async fn set_int(&self, op: &'static str, name: &str, value: i64, ttl_secs: u64) {
        let cmd = redis::cmd("SET").arg(Self::key(name)).arg(value).arg("EX").arg(ttl_secs).to_owned();
        self.run(op, &cmd).await;
    }

    /// Increments Django's version key `name` when it exists, so Django
    /// rebuilds what it versions.
    pub async fn bump(&self, name: &str) {
        let cmd = redis::cmd("EVAL").arg(BUMP_EXISTING).arg(1).arg(Self::key(name)).to_owned();
        self.run("bump", &cmd).await;
    }

    /// Bumps [`IG_LIST_VERSION`]: Django rebuilds its cached IG lists, which
    /// show member counts and each group's community partners.
    pub async fn bump_ig_list(&self) {
        self.bump(IG_LIST_VERSION).await;
    }

    /// Runs the Lua `script` on the key Django stores `name` under, with
    /// `args` as `ARGV`. `None` when the cache is absent, fails or is slow;
    /// a failure is counted and logged under `op`.
    pub async fn eval<T: redis::FromRedisValue>(
        &self,
        op: &'static str,
        script: &str,
        name: &str,
        args: &[i64],
    ) -> Option<T> {
        self.query(op, &Self::script(script, name, args), Level::Warn).await
    }

    /// [`eval`](Self::eval) for a read made on every request: a failure is
    /// counted but logged only at debug level, so an outage does not flood
    /// the log.
    pub async fn eval_read<T: redis::FromRedisValue>(
        &self,
        op: &'static str,
        script: &str,
        name: &str,
        args: &[i64],
    ) -> Option<T> {
        self.query(op, &Self::script(script, name, args), Level::Debug).await
    }

    fn script(script: &str, name: &str, args: &[i64]) -> redis::Cmd {
        redis::cmd("EVAL").arg(script).arg(1).arg(Self::key(name)).arg(args).to_owned()
    }

    async fn run(&self, op: &'static str, cmd: &redis::Cmd) {
        self.query::<redis::Value>(op, cmd, Level::Warn).await;
    }

    async fn query<T: redis::FromRedisValue>(&self, op: &'static str, cmd: &redis::Cmd, level: Level) -> Option<T> {
        let mut conn = self.0.clone()?;
        let failed = match tokio::time::timeout(TIMEOUT, cmd.query_async::<T>(&mut conn)).await {
            Ok(Ok(v)) => return Some(v),
            Ok(Err(e)) => e.to_string(),
            Err(_) => "timed out".to_owned(),
        };
        metrics::counter!("mulearn_django_cache_errors_total", "op" => op).increment(1);
        match level {
            Level::Warn => tracing::warn!(op, error = %failed, "Django cache call failed"),
            Level::Debug => tracing::debug!(op, error = %failed, "Django cache call failed"),
        }
        None
    }
}

/// How loudly a failed call is logged.
#[derive(Clone, Copy)]
enum Level {
    Warn,
    Debug,
}
