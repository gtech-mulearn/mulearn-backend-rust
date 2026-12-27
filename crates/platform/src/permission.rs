//! Named permissions ([ADR 0021](../../../docs/adr/0021-permissions-named-in-code-roles-as-data-later.md)).
//!
//! A handler asks for a permission such as `location.create`, never for a role
//! title. [`RULES`] is the one place that says which roles grant each
//! permission today, copied from the Django decorator of the route it guards.
//! `docs/roles/permission-matrix.md` lists the same table, and a test keeps
//! the two equal.
//!
//! Grants come from the caller's verified, active, unrevoked `user_role_link`
//! rows, never from the roles in the token (Django ignored `revoked_at`
//! here, W2-TSK-23). They are cached for 60 s per user, as
//! Django does, under Django's own per-user version key in Redis: when either
//! system changes a user's roles it bumps the version, and both stop using the
//! old set at once.
//!
//! Titles are compared exactly, in Rust. The database collation folds case
//! and accents, so `"ai IGLead"` must not stand for the `AI` group's lead.
//!
//! A rule may also accept a dynamic management capability
//! ([`crate::capability`]), as Django's `capability_required` does.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use moka::future::Cache;
use sqlx::MySqlPool;

use crate::auth::AuthUser;
use crate::capability::Capabilities;
use crate::django_cache::DjangoCache;
use crate::envelope::ApiError;
use crate::sql::fetch_in;

/// Django's `ROLE_REQUIRED_MESSAGE`, the 403 text for a missing permission.
pub const ROLE_REQUIRED_MESSAGE: &str = "You do not have the required role to access this page.";

/// Django's `PERMISSION_REQUIRED_MESSAGE`, the 403 text of `capability_required`.
pub const PERMISSION_REQUIRED_MESSAGE: &str = "You do not have permission to access this resource.";

/// Role titles the rules use (Django's `RoleType`, `utils/types.py`).
#[path = "permission_role.rs"]
pub mod role;

/// Roles that are data, not access: the boards, profile ranks and interest
/// group member labels read them. No rule may grant a permission through one
/// (ADR 0021, point 4; `Enabler` left the list in wave 3, when it began to
/// grant the enabler workspace and campus reads, as Django's checks do, and
/// `Mentor` in wave 4b, when it began to grant the mentor workspace and
/// nothing else). Interest group member labels are titled after the group's
/// name and are never used by a rule either.
pub const DATA_ROLES: &[&str] = &["Student"];

#[path = "permission_names.rs"]
mod names;
pub use names::Permission;

#[path = "permission_all.rs"]
mod all;

#[path = "permission_rules.rs"]
mod rules;
pub use rules::{Grant, RULES, Rule};

#[path = "permission_scope.rs"]
mod scope;
pub use scope::ScopeKind;

#[path = "permission_grants.rs"]
mod grants;
pub use grants::{Because, Effective, Held, ScopeRule, Sourced};

#[path = "permission_source.rs"]
mod source;
pub use source::{AccessConfig, AccessSource};

/// The first fill of the grant tables from the code, and the comparison
/// between them (roles-as-data plan, step 3).
#[path = "permission_seed.rs"]
pub mod seed;

/// The access audit trail.
#[path = "permission_audit.rs"]
pub mod audit;

/// Where a caller holds a permission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// Everywhere.
    Everywhere,
    /// Only inside these interest groups (ids). Never empty.
    InIgs(BTreeSet<String>),
    /// Nowhere.
    Nowhere,
}

impl Access {
    /// Whether the caller may act on this interest group.
    pub fn covers_ig(&self, ig_id: &str) -> bool {
        match self {
            Self::Everywhere => true,
            Self::InIgs(ids) => ids.contains(ig_id),
            Self::Nowhere => false,
        }
    }
}

#[path = "permission_set.rs"]
mod set;
pub use set::RoleSet;

/// The catalogue as the role editor and the tools read it: resource rules and
/// the JSON copy in `docs/roles/catalogue.json`.
#[path = "permission_catalogue.rs"]
pub mod catalogue;

/// Django's per-user cache key: the id without spaces, case or hyphens.
fn user_key(user_id: &str) -> String {
    user_id.trim().to_lowercase().replace('-', "")
}

/// The name of Django's role version for the user (stored under
/// [`DjangoCache::key`]).
fn version_name(user_id: &str) -> String {
    format!("verified_roles:version:{}", user_key(user_id))
}

/// How long a version may stay in Redis (Django's `_VERIFIED_ROLES_VERSION_TTL`).
const VERSION_TTL_SECS: i64 = 24 * 60 * 60;
/// Django's `_bump_verified_roles`: increment the version, or start one
/// from the clock when there is none.
const BUMP: &str = "if redis.call('EXISTS', KEYS[1]) == 1 then return redis.call('INCR', KEYS[1]) end \
                    redis.call('SET', KEYS[1], ARGV[1], 'NX', 'EX', ARGV[2]) return 0";
/// Django's `_verified_roles_version`: the version, created from the clock
/// when missing.
const READ_VERSION: &str = "local v = redis.call('GET', KEYS[1]) if v then return v end \
                            redis.call('SET', KEYS[1], ARGV[1], 'NX', 'EX', ARGV[2]) return redis.call('GET', KEYS[1])";

/// The global version of the role grants (stored under [`DjangoCache::key`]),
/// bumped when the editor changes a role's grants.
const GRANTS_VERSION: &str = "access_grants:version";
/// Both versions a grants decision depends on, in one call: each key's value,
/// created from the clock when missing.
const READ_VERSIONS: &str = "local out = {} for i, k in ipairs(KEYS) do local v = redis.call('GET', k) \
                             if not v then redis.call('SET', k, ARGV[1], 'NX', 'EX', ARGV[2]) v = redis.call('GET', k) end \
                             out[i] = v or '0' end return out";

/// Answers permission checks. Cheap to clone.
#[derive(Clone)]
pub struct Permissions {
    pool: MySqlPool,
    django_cache: DjangoCache,
    roles: Cache<String, (i64, Arc<RoleSet>)>,
    capabilities: Capabilities,
    config: AccessConfig,
    grants: source::GrantStore,
}

impl std::fmt::Debug for Permissions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Permissions").finish_non_exhaustive()
    }
}

impl Permissions {
    /// A checker with a 60-second role cache (Django's `VERIFIED_ROLES_CACHE_TTL`).
    pub fn new(pool: MySqlPool, django_cache: DjangoCache) -> Self {
        let roles = Cache::builder().max_capacity(100_000).time_to_live(Duration::from_secs(60)).build();
        let capabilities = Capabilities::new(pool.clone(), django_cache.clone());
        let grants = source::GrantStore::new(pool.clone());
        Self { pool, django_cache, roles, capabilities, config: AccessConfig::default(), grants }
    }

    /// The same checker deciding from the source `config` names.
    #[must_use]
    pub fn with_config(mut self, config: AccessConfig) -> Self {
        self.config = config;
        self
    }

    /// Which table decides.
    pub fn config(&self) -> &AccessConfig {
        &self.config
    }

    /// The capability grants behind the rules.
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// The caller's verified, active, unrevoked role titles.
    pub async fn roles(&self, user_id: &str) -> Result<Arc<RoleSet>, ApiError> {
        let key = user_key(user_id);
        // Read the version BEFORE the rows, as Django does: a set loaded from
        // rows older than a bump is stored under the old version and never used.
        let version = self.version(user_id).await;
        if let Some((cached, set)) = self.roles.get(&key).await
            && cached == version
        {
            return Ok(set);
        }
        let titles: Vec<(String,)> = sqlx::query_as(concat!(
            "SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND ",
            crate::held_link!("l")
        ))
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        let set = Arc::new(RoleSet::from_titles(titles.into_iter().map(|(t,)| t)));
        self.roles.insert(key, (version, set.clone())).await;
        Ok(set)
    }

    /// Where `user` holds `permission`, from the source the settings name
    /// (see [`AccessSource`]).
    pub async fn access(&self, user: &AuthUser, permission: Permission) -> Result<Access, ApiError> {
        if self.config.grants_decide(permission) {
            return Ok(self.effective(user.id()).await?.access(permission));
        }
        let code = self.code_access(user, permission).await?;
        if self.config.source == AccessSource::Shadow {
            self.shadow(user.id(), permission, &code).await;
        }
        Ok(code)
    }

    /// Where `user` holds every permission they hold, decided as
    /// [`access`](Self::access) decides each: what `GET /me/access` returns.
    ///
    /// # Errors
    /// A failed role, capability or grant read.
    pub async fn all_access(&self, user: &AuthUser) -> Result<Vec<(Permission, Access)>, ApiError> {
        let grants =
            if self.config.source == AccessSource::Grants { Some(self.effective(user.id()).await?) } else { None };
        let mut all = Vec::new();
        for permission in Permission::ALL.iter().copied() {
            let access = match &grants {
                Some(effective) if self.config.grants_decide(permission) => effective.access(permission),
                _ => self.code_access(user, permission).await?,
            };
            if access != Access::Nowhere {
                all.push((permission, access));
            }
        }
        Ok(all)
    }

    /// What `user_id` may do according to the grant tables, whichever
    /// source decides (the editor's "what can this person do" view).
    ///
    /// # Errors
    /// A failed grant read.
    pub async fn effective(&self, user_id: &str) -> Result<Arc<Effective>, ApiError> {
        let versions = self.versions(user_id).await;
        self.grants.effective(user_id, user_key(user_id), versions).await
    }

    /// Every grant `user_id` holds by the grant tables and where each comes
    /// from (a role link or a direct grant), read now: the editor's
    /// "because". The role grants come from the cached table.
    ///
    /// # Errors
    /// A failed grant read.
    pub async fn explain(&self, user_id: &str) -> Result<Vec<Sourced>, ApiError> {
        let (_, version) = self.versions(user_id).await;
        self.grants.explain(user_id, version).await
    }

    /// Makes every cached grant decision stale, here and in the other
    /// processes: call it after changing `role_grant` rows.
    pub async fn grants_changed(&self) {
        self.grants.forget_all();
        let _: Option<i64> =
            self.django_cache.eval("grants_bump", BUMP, GRANTS_VERSION, &[now_ns(), VERSION_TTL_SECS]).await;
    }

    /// Compares the grant tables' decision with the code's, counting and
    /// logging a difference. A failed read is logged, never answered.
    async fn shadow(&self, user_id: &str, permission: Permission, code: &Access) {
        match self.effective(user_id).await {
            Ok(effective) => {
                let grants = effective.access(permission);
                if &grants != code {
                    metrics::counter!("mulearn_access_shadow_mismatches_total", "permission" => permission.name())
                        .increment(1);
                    tracing::warn!(permission = permission.name(), user_id, ?code, ?grants, "access shadow mismatch");
                }
            }
            Err(failed) => tracing::debug!(error = %failed, "access shadow read failed"),
        }
    }

    /// The user's role version and the global grants version, created when
    /// missing; `(0, 0)` without Redis.
    async fn versions(&self, user_id: &str) -> (i64, i64) {
        let names = [version_name(user_id), GRANTS_VERSION.to_owned()];
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let args = [now_ns(), VERSION_TTL_SECS];
        let read: Option<Vec<String>> =
            self.django_cache.eval_read_names("access_versions", READ_VERSIONS, &names, &args).await;
        let number = |v: Option<&String>| v.and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        read.map_or((0, 0), |v| (number(v.first()), number(v.get(1))))
    }

    /// Where `user` holds `permission` by the code table and the capability rows.
    async fn code_access(&self, user: &AuthUser, permission: Permission) -> Result<Access, ApiError> {
        let rule = permission.rule();
        let roles = self.roles(user.id()).await?;
        if roles.grants_everywhere(rule) {
            return Ok(Access::Everywhere);
        }
        if let Some(kind) = rule.grant.capability
            && self.capabilities.grants(kind).await?.holds(user.id(), &roles)
        {
            return Ok(Access::Everywhere);
        }
        if !rule.grant.per_ig_lead {
            return Ok(Access::Nowhere);
        }
        let codes: BTreeSet<&str> = roles.per_ig_lead_codes().collect();
        let ids = self.ig_ids_with_codes(&codes).await?;
        Ok(if ids.is_empty() { Access::Nowhere } else { Access::InIgs(ids) })
    }

    /// Whether `user` holds `permission` everywhere: for routes open to
    /// others too, where the action widens what the caller may see or do.
    ///
    /// # Errors
    /// A failed role or capability read.
    pub async fn everywhere(&self, user: &AuthUser, permission: Permission) -> Result<bool, ApiError> {
        Ok(self.access(user, permission).await? == Access::Everywhere)
    }

    /// `Ok` when `user` holds `permission` everywhere; otherwise Django's 403.
    pub async fn require(&self, user: &AuthUser, permission: Permission) -> Result<(), ApiError> {
        match self.access(user, permission).await? {
            Access::Everywhere => Ok(()),
            _ => Err(forbidden(permission)),
        }
    }

    /// Where `user` holds `permission`, or Django's 403 when it is nowhere.
    pub async fn require_somewhere(&self, user: &AuthUser, permission: Permission) -> Result<Access, ApiError> {
        match self.access(user, permission).await? {
            Access::Nowhere => Err(forbidden(permission)),
            access => Ok(access),
        }
    }

    /// Makes the user's cached roles stale here and in Django. Call it after
    /// writing their `user_role_link` rows: Django's signals do not see SQL
    /// written by Rust.
    pub async fn invalidate(&self, user_id: &str) {
        self.invalidate_many(&[user_id]).await;
    }

    /// [`invalidate`](Self::invalidate) for many users at once: each user
    /// once, however often or however spelled they are listed, and Django's
    /// versions moved on in one round trip.
    pub async fn invalidate_many<S: AsRef<str>>(&self, user_ids: &[S]) {
        let keys: BTreeSet<String> = user_ids.iter().map(|u| user_key(u.as_ref())).collect();
        for key in &keys {
            self.roles.invalidate(key).await;
            self.grants.forget(key).await;
        }
        let names: Vec<String> = keys.iter().map(|k| version_name(k)).collect();
        self.django_cache.eval_each("role_bump", BUMP, &names, &[now_ns(), VERSION_TTL_SECS]).await;
    }

    /// Django's current role version for the user, created when missing (as
    /// `_verified_roles_version` does). `0` when Redis is not configured or
    /// does not answer in time: the 60-second cache alone then bounds staleness.
    async fn version(&self, user_id: &str) -> i64 {
        let (name, args) = (version_name(user_id), [now_ns(), VERSION_TTL_SECS]);
        let read = self.django_cache.eval_read::<Option<String>>("role_version", READ_VERSION, &name, &args).await;
        read.flatten().and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    }

    /// Ids of the interest groups whose code is exactly one of `codes`.
    async fn ig_ids_with_codes(&self, codes: &BTreeSet<&str>) -> Result<BTreeSet<String>, ApiError> {
        let codes_list: Vec<&str> = codes.iter().copied().collect();
        let rows: Vec<(String, String)> =
            fetch_in(&self.pool, "SELECT id, code FROM interest_group WHERE code IN ({ids})", &[], &codes_list).await?;
        Ok(rows.into_iter().filter(|(_, code)| codes.contains(code.as_str())).map(|(id, _)| id).collect())
    }
}

fn forbidden(permission: Permission) -> ApiError {
    ApiError::Forbidden(permission.rule().refusal().to_owned())
}

fn now_ns() -> i64 {
    chrono::Utc::now().timestamp_nanos_opt().unwrap_or(i64::MAX)
}

#[cfg(test)]
#[path = "permission_tests.rs"]
mod tests;
