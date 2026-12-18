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

    /// The connection, for callers with their own scripts.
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

    async fn run(&self, op: &'static str, cmd: &redis::Cmd) {
        let Some(mut conn) = self.0.clone() else { return };
        let failed = match tokio::time::timeout(TIMEOUT, cmd.query_async::<redis::Value>(&mut conn)).await {
            Ok(Ok(_)) => return,
            Ok(Err(e)) => e.to_string(),
            Err(_) => "timed out".to_owned(),
        };
        metrics::counter!("mulearn_django_cache_errors_total", "op" => op).increment(1);
        tracing::warn!(op, error = %failed, "Django cache call failed");
    }
}
