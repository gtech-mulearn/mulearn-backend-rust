//! Dynamic management capabilities: Django's `dynamic_user` and
//! `dynamic_role` grants (`utils/permission.py:get_dynamic_access`,
//! `has_capability`). An Admin edits them on the dashboard's dynamic
//! management page, so they are data, not code.
//!
//! A user holds a capability when a `dynamic_user` row names them, or a
//! `dynamic_role` row names a role they hold verified, active and unrevoked. Role titles
//! are compared exactly, in Rust, as in [`crate::permission`].
//!
//! The grants of a type are cached for 60 seconds ([ADR 0016](../../../docs/adr/0016-sixty-second-freshness.md))
//! under Django's version key `dynamic_access:version`: an Admin's change
//! bumps it and both systems stop using the old grants at once.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use moka::future::Cache;
use sqlx::MySqlPool;

use crate::django_cache::DjangoCache;
use crate::envelope::ApiError;
use crate::permission::RoleSet;

/// Django's `ManagementType` values the rules use (`utils/types.py`).
pub mod kind {
    /// `ManagementType.PUSH_NOTIFICATIONS`: team announcements and push.
    pub const PUSH_NOTIFICATIONS: &str = "Push Notifications";
    /// `ManagementType.ACHIEVEMENT_MANAGEMENT`: achievement administration.
    pub const ACHIEVEMENT_MANAGEMENT: &str = "Achievement Management";
}

/// Django's `_DYNAMIC_ACCESS_VERSION_KEY` (stored under [`DjangoCache::key`]).
const VERSION_NAME: &str = "dynamic_access:version";

/// Django's `_dynamic_access_version`: the version, created from the clock
/// with no expiry when missing (`cache.add(key, time_ns(), None)`).
const READ_VERSION: &str = "local v = redis.call('GET', KEYS[1]) if v then return v end redis.call('SET', KEYS[1], ARGV[1], 'NX') \
     return redis.call('GET', KEYS[1])";

/// Who holds one capability.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Grants {
    /// Role titles, as stored.
    pub roles: BTreeSet<String>,
    /// User ids, normalised as Django's `_same_user_id` compares them.
    pub users: BTreeSet<String>,
}

impl Grants {
    /// Whether the user, holding `roles`, has the capability.
    ///
    /// ```
    /// use platform::capability::Grants;
    /// use platform::permission::RoleSet;
    /// let g = Grants::new(["Fellow"], ["0A1B-2C"]);
    /// assert!(g.holds("0a1b2c", &RoleSet::default()));
    /// assert!(g.holds("x", &RoleSet::from_titles(["Fellow"])));
    /// assert!(!g.holds("x", &RoleSet::from_titles(["fellow"])));
    /// ```
    pub fn holds(&self, user_id: &str, roles: &RoleSet) -> bool {
        self.users.contains(&normalise(user_id)) || self.roles.iter().any(|t| roles.contains(t))
    }

    /// Grants from role titles and user ids.
    pub fn new<R, U>(roles: R, users: U) -> Self
    where
        R: IntoIterator,
        R::Item: Into<String>,
        U: IntoIterator,
        U::Item: AsRef<str>,
    {
        Self {
            roles: roles.into_iter().map(Into::into).collect(),
            users: users.into_iter().map(|u| normalise(u.as_ref())).collect(),
        }
    }
}

/// Django's `_same_user_id`: spaces, case and UUID hyphens do not count.
fn normalise(user_id: &str) -> String {
    user_id.trim().to_lowercase().replace('-', "")
}

/// Loads and caches capability grants. Cheap to clone.
#[derive(Clone)]
pub struct Capabilities {
    pool: MySqlPool,
    django_cache: DjangoCache,
    cache: Cache<String, (i64, Arc<Grants>)>,
}

impl std::fmt::Debug for Capabilities {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Capabilities").finish_non_exhaustive()
    }
}

impl Capabilities {
    /// A loader with a 60-second cache.
    pub fn new(pool: MySqlPool, django_cache: DjangoCache) -> Self {
        let cache = Cache::builder().max_capacity(1_000).time_to_live(Duration::from_secs(60)).build();
        Self { pool, django_cache, cache }
    }

    /// Who holds capability `kind`.
    pub async fn grants(&self, kind: &str) -> Result<Arc<Grants>, ApiError> {
        // Read the version BEFORE the rows, as Django does (see `permission`).
        let version = self.version().await;
        if let Some((cached, grants)) = self.cache.get(kind).await
            && cached == version
        {
            return Ok(grants);
        }
        let roles: Vec<(String,)> =
            sqlx::query_as("SELECT r.title FROM dynamic_role d JOIN role r ON r.id = d.role WHERE d.type = ?")
                .bind(kind)
                .fetch_all(&self.pool)
                .await?;
        let users: Vec<(String,)> =
            sqlx::query_as("SELECT user_id FROM dynamic_user WHERE type = ?").bind(kind).fetch_all(&self.pool).await?;
        let grants = Arc::new(Grants::new(roles.into_iter().map(|(t,)| t), users.iter().map(|(u,)| u)));
        self.cache.insert(kind.to_owned(), (version, grants.clone())).await;
        Ok(grants)
    }

    /// Django's current version, created when missing. `0` when Redis is not
    /// configured or does not answer in time: the 60-second cache alone then
    /// bounds staleness.
    async fn version(&self) -> i64 {
        let args = [chrono::Utc::now().timestamp_nanos_opt().unwrap_or(i64::MAX)];
        let read =
            self.django_cache.eval_read::<Option<String>>("capability_version", READ_VERSION, VERSION_NAME, &args);
        read.await.flatten().and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    }
}
