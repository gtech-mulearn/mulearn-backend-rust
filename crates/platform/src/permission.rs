//! Named permissions ([ADR 0021](../../../docs/adr/0021-permissions-named-in-code-roles-as-data-later.md)).
//!
//! A handler asks for a permission such as `location.write`, never for a role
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
    /// Team announcements, push campaigns and the team activity log.
    TeamNotifyManage,
    /// Change the push settings.
    PushConfigWrite,
    /// Staff task administration: list, create, edit and delete tasks.
    TaskManage,
    /// Admin-only task actions: task-type writes, the legacy event list, and
    /// reviewing or reading the history of any task.
    TaskAdmin,
    /// Ask for a new interest group, list and cancel one's requests.
    IgRequest,
    /// Approve, reject or cancel any interest-group request.
    IgReview,
    /// Create, activate and deactivate interest groups.
    IgManage,
    /// Delete an interest group no one uses.
    IgDelete,
    /// Achievement administration: the catalog, rules, issuing, revoking
    /// and the logs.
    AchievementManage,
    /// Admin user management: the user list, its export, and reading,
    /// editing and deleting any user.
    UserManage,
    /// Role-link verification: the pending list, its export, verifying and
    /// removing role links.
    RoleVerify,
    /// Organisation-link verification: the pending list and verifying.
    /// Campus Leads act on their own college only (the handler narrows it).
    OrgLinkVerify,
    /// Read the zonal dashboard of one's own zone.
    ZonalDashboard,
    /// Read the district dashboard of one's own district.
    DistrictDashboard,
    /// Read one's own campus's staff pages (students, execom, chapters, events, analytics).
    /// Approved campus mentors read them too (the handler adds them).
    CampusRead,
    /// Manage one's own campus: transfers, execom, chapters, social links, mentors.
    CampusManage,
    /// The enabler workspace: one's verified campuses, their summary and notes.
    EnablerWorkspace,
    /// Role administration: role CRUD, the role list and export, users per role, bulk removal.
    RoleManage,
    /// Organisation administration: organisations, affiliations, departments, organisation requests.
    OrgManage,
    /// Create events and manage one's own (with the event's owners and co-owners); approved mentors and `CampusIGLead` titles are added by the handler.
    EventCreate,
    /// The admin tier of the event review queue, and featuring events.
    EventReview,
    /// Create, edit and delete skills, categories and task channels.
    CatalogManage,
    /// Feature flags and the app version keys.
    SettingsManage,
    /// Every problem statement: create, edit, re-link, publish, delete, remove interactions.
    ProblemStatementAdmin,
    /// Company staff pages; the handler adds the verified company the caller may act for.
    CompanyWorkspace,
    /// Every company: the list, details, verification, deactivation and the summary.
    CompanyAdmin,
    /// The mentor workspace; what a mentor may act on comes from their
    /// active grants (`mentors::scopes`), checked in the handler.
    MentorWorkspace,
    /// The mentor activity feed for campus staff; mentors read it through
    /// [`Permission::MentorWorkspace`].
    MentorActivity,
    /// Mentor administration: every application, assignment, revocation
    /// and deactivation.
    MentorAdmin,
    /// Create, edit, delete, import and export media content (every show, every record).
    MediaContentWrite,
    /// Announce new media content: everyone for the three campus shows, the
    /// tagged IGs' learners for Office Hours (a `{code} IGLead` of every tagged IG).
    MediaContentAnnounce,
    /// muComics administration: genres, comic create, and the creator's and editors' powers on every comic.
    ComicManage,
    /// muComics comment moderation: list every comment and remove any.
    ComicModerate,
}

impl Permission {
    /// Every permission, in [`RULES`] order.
    pub const ALL: &[Self] = &[
        Self::LocationRead,
        Self::LocationWrite,
        Self::CommunityPartnerWrite,
        Self::TeamNotifyManage,
        Self::PushConfigWrite,
        Self::TaskManage,
        Self::TaskAdmin,
        Self::IgRequest,
        Self::IgReview,
        Self::IgManage,
        Self::IgDelete,
        Self::AchievementManage,
        Self::UserManage,
        Self::RoleVerify,
        Self::OrgLinkVerify,
        Self::ZonalDashboard,
        Self::DistrictDashboard,
        Self::CampusRead,
        Self::CampusManage,
        Self::EnablerWorkspace,
        Self::RoleManage,
        Self::OrgManage,
        Self::EventCreate,
        Self::EventReview,
        Self::CatalogManage,
        Self::SettingsManage,
        Self::ProblemStatementAdmin,
        Self::CompanyWorkspace,
        Self::CompanyAdmin,
        Self::MentorWorkspace,
        Self::MentorActivity,
        Self::MentorAdmin,
        Self::MediaContentWrite,
        Self::MediaContentAnnounce,
        Self::ComicManage,
        Self::ComicModerate,
    ];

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
    /// A dynamic management type ([`crate::capability::kind`]) whose holders have it everywhere.
    pub capability: Option<&'static str>,
    /// The Django check it copies (backend `dev`).
    pub django: &'static str,
}

#[path = "permission_rules.rs"]
mod rules;
pub use rules::RULES;

impl Rule {
    /// Django's 403 text when the caller lacks it.
    pub fn refusal(&self) -> &'static str {
        if self.capability.is_some() { PERMISSION_REQUIRED_MESSAGE } else { ROLE_REQUIRED_MESSAGE }
    }
}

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

/// Answers permission checks. Cheap to clone.
#[derive(Clone)]
pub struct Permissions {
    pool: MySqlPool,
    django_cache: DjangoCache,
    roles: Cache<String, (i64, Arc<RoleSet>)>,
    capabilities: Capabilities,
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
        Self { pool, django_cache, roles, capabilities }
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

    /// Where `user` holds `permission`.
    pub async fn access(&self, user: &AuthUser, permission: Permission) -> Result<Access, ApiError> {
        let rule = permission.rule();
        let roles = self.roles(user.id()).await?;
        if roles.grants_everywhere(rule) {
            return Ok(Access::Everywhere);
        }
        if let Some(kind) = rule.capability
            && self.capabilities.grants(kind).await?.holds(user.id(), &roles)
        {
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
