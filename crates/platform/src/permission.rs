//! Named permissions ([ADR 0021](../../../docs/adr/0021-permissions-named-in-code-roles-as-data-later.md)).
//!
//! A handler asks for a permission such as `location.write`, never for a role
//! title. [`RULES`] is the one place that says which roles grant each
//! permission today, copied from the Django decorator of the route it guards.
//! `docs/roles/permission-matrix.md` lists the same table, and a test keeps
//! the two equal.
//!
//! Grants come from the caller's verified, active `user_role_link` rows,
//! never from the roles in the token. They are cached for 60 s per user, as
//! Django does, under Django's own per-user version key in Redis: when either
//! system changes a user's roles it bumps the version, and both stop using the
//! old set at once.
//!
//! Titles are compared exactly, in Rust. The database collation folds case
//! and accents, so `"ai IGLead"` must not stand for the `AI` group's lead.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use moka::future::Cache;
use sqlx::MySqlPool;

use crate::auth::AuthUser;
use crate::envelope::ApiError;
use crate::sql::marks;

/// Django's `ROLE_REQUIRED_MESSAGE`, the 403 text for a missing permission.
pub const ROLE_REQUIRED_MESSAGE: &str = "You do not have the required role to access this page.";

/// Role titles the rules use (Django's `RoleType`, `utils/types.py`).
pub mod role {
    /// `RoleType.ADMIN`.
    pub const ADMINS: &str = "Admins";
    /// `RoleType.ASSOCIATE`.
    pub const ASSOCIATE: &str = "Associate";
    /// `RoleType.IG_LEAD`: leads every interest group.
    pub const IG_LEAD: &str = "IG Lead";
    /// `RoleType.IG_LEAD_ROLE(code)` is `"{code} IGLead"`: leads one group.
    pub const PER_IG_LEAD_SUFFIX: &str = " IGLead";
    /// Titles issued before release 1.91 ended in `" CampusLead"`; Django
    /// reads them as `" CampusIGLead"` (`_with_renamed_role_titles`).
    pub const LEGACY_IG_CAMPUS_LEAD_SUFFIX: &str = " CampusLead";
    /// The current per-IG campus lead suffix.
    pub const IG_CAMPUS_LEAD_SUFFIX: &str = " CampusIGLead";
    /// `RoleType.IG_CAMPUS_COLEAD_ROLE(code)` is `"{code} CampusIGCoLead"`.
    pub const IG_CAMPUS_COLEAD_SUFFIX: &str = " CampusIGCoLead";
    /// `RoleType.CAMPUS_LEAD`.
    pub const CAMPUS_LEAD: &str = "Campus Lead";
    /// `RoleType.LEAD_ENABLER`.
    pub const LEAD_ENABLER: &str = "Lead Enabler";
    /// `RoleType.ENABLER`.
    pub const ENABLER: &str = "Enabler";
    /// The staff of one campus (`campus_staff_required`).
    pub const CAMPUS_STAFF: &[&str] = &[CAMPUS_LEAD, LEAD_ENABLER, ENABLER];
}

/// Roles that are data, not access: the boards, profile ranks and interest
/// group member labels read them. No rule may grant a permission through one
/// (ADR 0021, point 4). Interest group member labels are titled after the
/// group's name and are never used by a rule either.
pub const DATA_ROLES: &[&str] = &["Student", "Mentor", "Enabler"];

/// Every permission a handler can ask for. Add one per guarded action, with
/// its [`Rule`] at the same position in [`RULES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    /// Read the admin lists of countries, states, zones and districts.
    LocationRead,
    /// Create, edit and delete countries, states, zones and districts.
    LocationWrite,
    /// Create, edit and delete community partners and their IG links.
    CommunityPartnerWrite,
}

impl Permission {
    /// Every permission, in [`RULES`] order.
    pub const ALL: &[Self] = &[Self::LocationRead, Self::LocationWrite, Self::CommunityPartnerWrite];

    /// The rule that grants it.
    pub fn rule(self) -> &'static Rule {
        &RULES[self as usize]
    }

    /// The stable name, `module.action`.
    pub fn name(self) -> &'static str {
        self.rule().name
    }
}

/// What grants one permission today.
#[derive(Debug)]
pub struct Rule {
    /// The permission.
    pub permission: Permission,
    /// Stable name, `module.action`.
    pub name: &'static str,
    /// Role titles that grant it everywhere.
    pub everywhere: &'static [&'static str],
    /// Whether `"{code} IGLead"` grants it inside that one interest group.
    pub per_ig_lead: bool,
    /// The Django check it copies (backend `dev`).
    pub django: &'static str,
}

/// The permission table. Position `i` holds the rule of `Permission::ALL[i]`.
pub const RULES: &[Rule] = &[
    Rule {
        permission: Permission::LocationRead,
        name: "location.read",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        django: "api/dashboard/location/location_views.py `@role_required([ADMIN])` on `get`",
    },
    Rule {
        permission: Permission::LocationWrite,
        name: "location.write",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        django: "api/dashboard/location/location_views.py `@role_required([ADMIN])`",
    },
    Rule {
        permission: Permission::CommunityPartnerWrite,
        name: "community_partner.write",
        everywhere: &[role::ADMINS, role::ASSOCIATE, role::IG_LEAD],
        per_ig_lead: true,
        django: "api/dashboard/community_partner/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD])`; per-IG leads by ADR 0032",
    },
];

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

/// A user's verified, active role titles, compared exactly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleSet(BTreeSet<String>);

impl RoleSet {
    /// The titles as stored, plus the post-1.91 name of any legacy per-IG
    /// campus lead title.
    ///
    /// ```
    /// use platform::permission::RoleSet;
    /// let roles = RoleSet::from_titles(["Admins", "AI CampusLead"]);
    /// assert!(roles.contains("AI CampusIGLead") && roles.contains("AI CampusLead"));
    /// assert!(!roles.contains("admins"));
    /// ```
    pub fn from_titles<I, T>(titles: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        let mut set: BTreeSet<String> = titles.into_iter().map(Into::into).collect();
        let renamed: Vec<String> = set
            .iter()
            .filter_map(|t| t.strip_suffix(role::LEGACY_IG_CAMPUS_LEAD_SUFFIX))
            .map(|code| format!("{code}{}", role::IG_CAMPUS_LEAD_SUFFIX))
            .collect();
        set.extend(renamed);
        Self(set)
    }

    /// Whether the user holds exactly this title.
    pub fn contains(&self, title: &str) -> bool {
        self.0.contains(title)
    }

    /// The IG codes of the `"{code} IGLead"` titles held.
    ///
    /// ```
    /// use platform::permission::RoleSet;
    /// let roles = RoleSet::from_titles(["AI IGLead", "IG Lead", "AI CampusIGLead", " IGLead"]);
    /// assert_eq!(roles.per_ig_lead_codes().collect::<Vec<_>>(), ["AI"]);
    /// ```
    pub fn per_ig_lead_codes(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|t| t.strip_suffix(role::PER_IG_LEAD_SUFFIX)).filter(|code| !code.is_empty())
    }

    /// A title that ties the user to their current campus: campus staff, or
    /// a per-IG campus lead or co-lead ([ADR 0028](../../../docs/adr/0028-college-change-waits-for-campus-approval.md)).
    ///
    /// ```
    /// use platform::permission::RoleSet;
    /// assert_eq!(RoleSet::from_titles(["Student", "AI CampusLead"]).campus_role(), Some("AI CampusIGLead"));
    /// assert_eq!(RoleSet::from_titles(["Lead Enabler"]).campus_role(), Some("Lead Enabler"));
    /// assert_eq!(RoleSet::from_titles(["AI CampusIGCoLead"]).campus_role(), Some("AI CampusIGCoLead"));
    /// assert_eq!(RoleSet::from_titles(["Student", "Zonal Campus Lead", " CampusIGLead", "AI IGLead"]).campus_role(), None);
    /// ```
    pub fn campus_role(&self) -> Option<&str> {
        let per_ig = |t: &str| {
            [role::IG_CAMPUS_LEAD_SUFFIX, role::IG_CAMPUS_COLEAD_SUFFIX]
                .iter()
                .any(|suffix| t.strip_suffix(suffix).is_some_and(|code| !code.is_empty()))
        };
        self.0.iter().map(String::as_str).find(|t| role::CAMPUS_STAFF.contains(t) || per_ig(t))
    }

    /// Whether one of the titles grants `rule` everywhere.
    pub fn grants_everywhere(&self, rule: &Rule) -> bool {
        rule.everywhere.iter().any(|t| self.contains(t))
    }
}

/// Django's per-user cache key: the id without spaces, case or hyphens.
fn user_key(user_id: &str) -> String {
    user_id.trim().to_lowercase().replace('-', "")
}

/// Django's version key (django-redis format, cache version 1).
fn version_key(user_id: &str) -> String {
    format!(":1:verified_roles:version:{}", user_key(user_id))
}

/// How long a version may stay in Redis (Django's `_VERIFIED_ROLES_VERSION_TTL`).
const VERSION_TTL_SECS: u64 = 24 * 60 * 60;
/// How long to wait for Redis before falling back to the local cache alone.
const REDIS_TIMEOUT: Duration = Duration::from_millis(100);
/// Django's `_bump_verified_roles`: increment the version, or start one
/// from the clock when there is none.
const BUMP: &str = "if redis.call('EXISTS', KEYS[1]) == 1 then return redis.call('INCR', KEYS[1]) end \
                    redis.call('SET', KEYS[1], ARGV[1], 'NX', 'EX', ARGV[2]) return 0";
/// Django's `_verified_roles_version`: the version, created from the clock
/// when missing.
const READ_VERSION: &str = "local v = redis.call('GET', KEYS[1]) if v then return v end \
                            redis.call('SET', KEYS[1], ARGV[1], 'NX', 'EX', ARGV[2]) return redis.call('GET', KEYS[1])";

/// Answers permission checks. Cheap to clone.
#[derive(Clone)]
pub struct Permissions {
    pool: MySqlPool,
    django_cache: Option<redis::aio::ConnectionManager>,
    roles: Cache<String, (i64, Arc<RoleSet>)>,
}

impl std::fmt::Debug for Permissions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Permissions").finish_non_exhaustive()
    }
}

impl Permissions {
    /// A checker with a 60-second role cache (Django's `VERIFIED_ROLES_CACHE_TTL`).
    pub fn new(pool: MySqlPool, django_cache: Option<redis::aio::ConnectionManager>) -> Self {
        let roles = Cache::builder().max_capacity(100_000).time_to_live(Duration::from_secs(60)).build();
        Self { pool, django_cache, roles }
    }

    /// The caller's verified, active role titles.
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
        let titles: Vec<(String,)> = sqlx::query_as(
            "SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id
             WHERE l.user_id = ? AND l.verified = 1 AND l.is_active = 1",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        let set = Arc::new(RoleSet::from_titles(titles.into_iter().map(|(t,)| t)));
        self.roles.insert(key, (version, set.clone())).await;
        Ok(set)
    }

    /// Where `user` holds `permission`.
    pub async fn access(&self, user: &AuthUser, permission: Permission) -> Result<Access, ApiError> {
        let rule = permission.rule();
        let roles = self.roles(user.id()).await?;
        if roles.grants_everywhere(rule) {
            return Ok(Access::Everywhere);
        }
        if !rule.per_ig_lead {
            return Ok(Access::Nowhere);
        }
        let codes: BTreeSet<&str> = roles.per_ig_lead_codes().collect();
        let ids = self.ig_ids_with_codes(&codes).await?;
        Ok(if ids.is_empty() { Access::Nowhere } else { Access::InIgs(ids) })
    }

    /// `Ok` when `user` holds `permission` everywhere; otherwise Django's 403.
    pub async fn require(&self, user: &AuthUser, permission: Permission) -> Result<(), ApiError> {
        match self.access(user, permission).await? {
            Access::Everywhere => Ok(()),
            _ => Err(forbidden()),
        }
    }

    /// Where `user` holds `permission`, or Django's 403 when it is nowhere.
    pub async fn require_somewhere(&self, user: &AuthUser, permission: Permission) -> Result<Access, ApiError> {
        match self.access(user, permission).await? {
            Access::Nowhere => Err(forbidden()),
            access => Ok(access),
        }
    }

    /// Makes the user's cached roles stale here and in Django. Call it after
    /// writing their `user_role_link` rows: Django's signals do not see SQL
    /// written by Rust.
    pub async fn invalidate(&self, user_id: &str) {
        self.roles.invalidate(&user_key(user_id)).await;
        let Some(mut conn) = self.django_cache.clone() else { return };
        let cmd = redis::cmd("EVAL")
            .arg(BUMP)
            .arg(1)
            .arg(version_key(user_id))
            .arg(now_ns())
            .arg(VERSION_TTL_SECS)
            .to_owned();
        match tokio::time::timeout(REDIS_TIMEOUT, cmd.query_async::<i64>(&mut conn)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => tracing::warn!(error = %e, "could not bump Django's role version"),
            Err(_) => tracing::warn!("timed out bumping Django's role version"),
        }
    }

    /// Django's current role version for the user, created when missing (as
    /// `_verified_roles_version` does). `0` when Redis is not configured or
    /// does not answer in time: the 60-second cache alone then bounds staleness.
    async fn version(&self, user_id: &str) -> i64 {
        let Some(mut conn) = self.django_cache.clone() else { return 0 };
        let cmd = redis::cmd("EVAL")
            .arg(READ_VERSION)
            .arg(1)
            .arg(version_key(user_id))
            .arg(now_ns())
            .arg(VERSION_TTL_SECS)
            .to_owned();
        match tokio::time::timeout(REDIS_TIMEOUT, cmd.query_async::<Option<String>>(&mut conn)).await {
            Ok(Ok(Some(v))) => v.trim().parse().unwrap_or(0),
            Ok(Ok(None)) => 0,
            Ok(Err(e)) => {
                metrics::counter!("mulearn_django_cache_errors_total", "op" => "role_version").increment(1);
                tracing::debug!(error = %e, "role version unreadable");
                0
            }
            Err(_) => {
                metrics::counter!("mulearn_django_cache_errors_total", "op" => "role_version").increment(1);
                0
            }
        }
    }

    /// Ids of the interest groups whose code is exactly one of `codes`.
    async fn ig_ids_with_codes(&self, codes: &BTreeSet<&str>) -> Result<BTreeSet<String>, ApiError> {
        if codes.is_empty() {
            return Ok(BTreeSet::new());
        }
        let list = marks(codes.len());
        let sql = format!("SELECT id, code FROM interest_group WHERE code IN ({list})");
        let mut query = sqlx::query_as::<_, (String, String)>(sqlx::AssertSqlSafe(sql));
        for code in codes {
            query = query.bind(*code);
        }
        let rows = query.fetch_all(&self.pool).await?;
        Ok(rows.into_iter().filter(|(_, code)| codes.contains(code.as_str())).map(|(id, _)| id).collect())
    }
}

fn forbidden() -> ApiError {
    ApiError::Forbidden(ROLE_REQUIRED_MESSAGE.to_owned())
}

fn now_ns() -> i64 {
    chrono::Utc::now().timestamp_nanos_opt().unwrap_or(i64::MAX)
}

#[cfg(test)]
#[path = "permission_tests.rs"]
mod tests;
