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

/// The budget of [`DjangoCache::run_script`]: its callers fail closed, so a
/// slow answer costs a refused request, not a page that renders without
/// the cache; it gets more time than a best-effort call.
pub const SCRIPT_TIMEOUT: Duration = Duration::from_secs(1);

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

    /// [`eval_read`](Self::eval_read) over several names in one call
    /// (`KEYS[1]`, `KEYS[2]`, ...), for values read together, such as a
    /// user's role version and the global grants version.
    pub async fn eval_read_names<T: redis::FromRedisValue>(
        &self,
        op: &'static str,
        script: &str,
        names: &[&str],
        args: &[i64],
    ) -> Option<T> {
        let keys: Vec<String> = names.iter().map(|name| Self::key(name)).collect();
        let cmd = redis::cmd("EVAL").arg(script).arg(keys.len()).arg(keys).arg(args).to_owned();
        self.query(op, &cmd, Level::Debug).await
    }

    /// Runs the Lua `script` on `keys` as they are (keys Rust owns, not
    /// Django's `:1:` names) with `args`, for state that must not be lost
    /// silently, such as verification codes. Unlike [`eval`](Self::eval), an
    /// absent, failing or slow cache is an error the caller answers.
    ///
    /// # Errors
    /// [`Unavailable`] when the cache is absent, fails or is slow.
    pub async fn run_script<T: redis::FromRedisValue>(
        &self,
        op: &'static str,
        script: &str,
        keys: &[String],
        args: &[String],
    ) -> Result<T, Unavailable> {
        let cmd = redis::cmd("EVAL").arg(script).arg(keys.len()).arg(keys).arg(args).to_owned();
        self.try_query(op, &cmd, SCRIPT_TIMEOUT).await.map_err(|failed| {
            tracing::warn!(op, error = %failed, "Redis script failed");
            Unavailable(failed)
        })
    }

    /// [`eval`](Self::eval) of `script` on each of `names`, with the same
    /// `args`, in one round trip (a pipeline); nothing is sent for no names.
    pub async fn eval_each(&self, op: &'static str, script: &str, names: &[String], args: &[i64]) {
        let Some(mut conn) = self.0.clone() else { return };
        if names.is_empty() {
            return;
        }
        let mut pipe = redis::pipe();
        for name in names {
            pipe.add_command(Self::script(script, name, args)).ignore();
        }
        if let Err(failed) = timed(op, TIMEOUT, pipe.query_async::<()>(&mut conn)).await {
            tracing::warn!(op, error = %failed, "Django cache call failed");
        }
    }

    fn script(script: &str, name: &str, args: &[i64]) -> redis::Cmd {
        redis::cmd("EVAL").arg(script).arg(1).arg(Self::key(name)).arg(args).to_owned()
    }

    async fn run(&self, op: &'static str, cmd: &redis::Cmd) {
        self.query::<redis::Value>(op, cmd, Level::Warn).await;
    }

    async fn query<T: redis::FromRedisValue>(&self, op: &'static str, cmd: &redis::Cmd, level: Level) -> Option<T> {
        self.0.as_ref()?;
        let failed = match self.try_query(op, cmd, TIMEOUT).await {
            Ok(v) => return Some(v),
            Err(failed) => failed,
        };
        match level {
            Level::Warn => tracing::warn!(op, error = %failed, "Django cache call failed"),
            Level::Debug => tracing::debug!(op, error = %failed, "Django cache call failed"),
        }
        None
    }
}

impl DjangoCache {
    /// One call within [`TIMEOUT`]; a failure is counted under `op`.
    async fn try_query<T: redis::FromRedisValue>(
        &self,
        op: &'static str,
        cmd: &redis::Cmd,
        budget: Duration,
    ) -> Result<T, String> {
        let Some(mut conn) = self.0.clone() else { return Err("not configured".to_owned()) };
        timed(op, budget, cmd.query_async::<T>(&mut conn)).await
    }
}

/// Awaits `call` for at most `budget`; a failure is counted under `op`.
async fn timed<T>(
    op: &'static str,
    budget: Duration,
    call: impl Future<Output = redis::RedisResult<T>>,
) -> Result<T, String> {
    let failed = match tokio::time::timeout(budget, call).await {
        Ok(Ok(v)) => return Ok(v),
        Ok(Err(e)) => e.to_string(),
        Err(_) => "timed out".to_owned(),
    };
    metrics::counter!("mulearn_django_cache_errors_total", "op" => op).increment(1);
    Err(failed)
}

/// The cache could not run a call that must not fail silently.
#[derive(Debug, thiserror::Error)]
#[error("cache unavailable: {0}")]
pub struct Unavailable(String);

/// How loudly a failed call is logged.
#[derive(Clone, Copy)]
enum Level {
    Warn,
    Debug,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_a_cache_a_script_is_an_error_and_a_best_effort_call_nothing() {
        let cache = DjangoCache::default();
        let err = cache.run_script::<i64>("test", "return 1", &[], &[]).await.unwrap_err();
        assert_eq!(err.to_string(), "cache unavailable: not configured");
        assert_eq!(cache.get_int("test", "x").await, None);
    }
}
