//! Where decisions come from (roles-as-data plan, steps 5 and 6).
//!
//! `MULEARN_RS_ACCESS_SOURCE` picks it:
//! - `code`, the default: the table in [`super::RULES`] and the capability
//!   rows, as before the grant tables existed;
//! - `shadow`: the code decides, the grant tables decide too, and every
//!   difference is counted (`mulearn_access_shadow_mismatches_total`) and
//!   logged, so the seeded grants are proven equal on real traffic before
//!   the switch;
//! - `grants`: the grant tables decide, for the areas listed in
//!   `MULEARN_RS_ACCESS_GRANT_AREAS` (comma-separated, such as
//!   `voucher,event`), or for every area when it is unset.
//!
//! The grant store caches the role grants process-wide under a global
//! version in Redis, bumped when the editor changes a role, and each user's
//! decisions under their role version and that global one.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use moka::future::Cache;
use sqlx::MySqlPool;

use super::{Because, Effective, Held, Permission, RULES, ScopeKind, ScopeRule, Sourced};
use crate::envelope::ApiError;
use crate::sql::fetch_in;

/// Which table decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AccessSource {
    /// The code table and the capability rows.
    #[default]
    Code,
    /// The code decides; the grant tables are compared with it.
    Shadow,
    /// The grant tables decide.
    Grants,
}

impl AccessSource {
    /// The setting's value for this source.
    ///
    /// ```
    /// use platform::permission::AccessSource;
    /// assert_eq!(AccessSource::Shadow.name(), "shadow");
    /// ```
    pub const fn name(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Shadow => "shadow",
            Self::Grants => "grants",
        }
    }
}

/// The source settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccessConfig {
    /// Which table decides.
    pub source: AccessSource,
    /// With [`AccessSource::Grants`], the areas the grants decide; `None`
    /// for every area.
    pub grant_areas: Option<BTreeSet<String>>,
}

impl AccessConfig {
    /// Reads `MULEARN_RS_ACCESS_SOURCE` and `MULEARN_RS_ACCESS_GRANT_AREAS`.
    /// An unknown source or area is an error: a typo must not leave the
    /// wrong table deciding.
    ///
    /// ```
    /// use platform::permission::{AccessConfig, AccessSource, Permission};
    /// let config = AccessConfig::parse(Some("grants"), Some("voucher, event")).unwrap();
    /// assert!(config.grants_decide(Permission::VoucherCreate));
    /// assert!(!config.grants_decide(Permission::LocationCreate), "not a listed area");
    /// assert_eq!(AccessConfig::parse(None, None).unwrap().source, AccessSource::Code);
    /// assert!(AccessConfig::parse(Some("grant"), None).is_err());
    /// assert!(AccessConfig::parse(Some("grants"), Some("vouchers")).is_err());
    /// ```
    ///
    /// # Errors
    /// An unknown source, an unknown area, or areas without the `grants` source.
    pub fn parse(source: Option<&str>, areas: Option<&str>) -> Result<Self, String> {
        let source = match source.map(str::trim) {
            None | Some("" | "code") => AccessSource::Code,
            Some("shadow") => AccessSource::Shadow,
            Some("grants") => AccessSource::Grants,
            Some(other) => {
                return Err(format!("MULEARN_RS_ACCESS_SOURCE must be code, shadow or grants, not {other:?}"));
            }
        };
        let listed: BTreeSet<String> =
            areas.unwrap_or("").split(',').map(str::trim).filter(|a| !a.is_empty()).map(str::to_owned).collect();
        if let Some(unknown) = listed.iter().find(|a| !RULES.iter().any(|r| r.area() == a.as_str())) {
            return Err(format!("MULEARN_RS_ACCESS_GRANT_AREAS names no permission area: {unknown:?}"));
        }
        if !listed.is_empty() && source != AccessSource::Grants {
            return Err("MULEARN_RS_ACCESS_GRANT_AREAS needs MULEARN_RS_ACCESS_SOURCE=grants".to_owned());
        }
        Ok(Self { source, grant_areas: (!listed.is_empty()).then_some(listed) })
    }

    /// Whether the grant tables decide `permission`.
    pub fn grants_decide(&self, permission: Permission) -> bool {
        self.source == AccessSource::Grants
            && self.grant_areas.as_ref().is_none_or(|areas| areas.contains(permission.rule().area()))
    }
}

/// The role grants: each role's permissions and their rules.
pub(super) type RoleGrants = HashMap<String, Vec<(Permission, ScopeRule)>>;

/// The grant tables, cached.
#[derive(Clone)]
pub(super) struct GrantStore {
    pool: MySqlPool,
    table: Cache<(), (i64, Arc<RoleGrants>)>,
    effective: Cache<String, ((i64, i64), Arc<Effective>)>,
}

impl GrantStore {
    /// A store with 60-second caches, as the role cache: they bound how stale
    /// a decision can get when Redis does not answer.
    pub(super) fn new(pool: MySqlPool) -> Self {
        let ttl = Duration::from_secs(60);
        let table = Cache::builder().max_capacity(1).time_to_live(ttl).build();
        let effective = Cache::builder().max_capacity(100_000).time_to_live(ttl).build();
        Self { pool, table, effective }
    }

    /// What the user may do, cached under `key` for `versions` (their role
    /// version, the global grants version).
    pub(super) async fn effective(
        &self,
        user_id: &str,
        key: String,
        versions: (i64, i64),
    ) -> Result<Arc<Effective>, ApiError> {
        if let Some((cached, effective)) = self.effective.get(&key).await
            && cached == versions
        {
            return Ok(effective);
        }
        let table = self.table(versions.1).await?;
        let held = self.read(user_id, &table).await?.into_iter().map(|s| s.held);
        let effective = Arc::new(Effective::from_held(held));
        self.effective.insert(key, (versions, effective.clone())).await;
        Ok(effective)
    }

    /// Every grant the user holds and its source, read now; the role grants
    /// from the table cached under `version`.
    pub(super) async fn explain(&self, user_id: &str, version: i64) -> Result<Vec<Sourced>, ApiError> {
        let table = self.table(version).await?;
        self.read(user_id, &table).await
    }

    /// Forgets one user's decisions.
    pub(super) async fn forget(&self, key: &str) {
        self.effective.invalidate(key).await;
    }

    /// Forgets everything: the role grants changed.
    pub(super) fn forget_all(&self) {
        self.table.invalidate_all();
        self.effective.invalidate_all();
    }

    async fn table(&self, version: i64) -> Result<Arc<RoleGrants>, ApiError> {
        if let Some((cached, table)) = self.table.get(&()).await
            && cached == version
        {
            return Ok(table);
        }
        let rows: Vec<(String, String, String)> =
            sqlx::query_as("SELECT role_id, permission, scope_rule FROM role_grant").fetch_all(&self.pool).await?;
        let table = Arc::new(role_grants(rows));
        self.table.insert((), (version, table.clone())).await;
        Ok(table)
    }

    async fn read(&self, user_id: &str, table: &RoleGrants) -> Result<Vec<Sourced>, ApiError> {
        let links: Vec<Link> = sqlx::query_as(concat!(
            "SELECT l.id, l.role_id, r.title, l.ig_id FROM user_role_link l JOIN role r ON r.id = l.role_id \
             WHERE l.user_id = ? AND ",
            crate::held_link!("l")
        ))
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        let direct: Vec<DirectRow> = sqlx::query_as(
            "SELECT id, permission, CAST(scope_rule AS CHAR), ig_id FROM user_grant \
             WHERE user_id = ? AND (expires_at IS NULL OR expires_at > UTC_TIMESTAMP())",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        let codes: Vec<&str> =
            links.iter().filter(|l| l.3.is_none()).filter_map(|l| ScopeKind::ig_code(&l.2)).collect();
        let by_code: HashMap<String, String> = if codes.is_empty() {
            HashMap::new()
        } else {
            let rows: Vec<(String, String)> =
                fetch_in(&self.pool, "SELECT code, id FROM interest_group WHERE code IN ({ids})", &[], &codes).await?;
            rows.into_iter().collect()
        };
        Ok(sourced(&links, &by_code, table, direct))
    }
}

/// A held role link: link id, role id, title, interest group.
pub(super) type Link = (String, String, String, Option<String>);

/// An unexpired direct grant: id, permission, rule, interest group.
pub(super) type DirectRow = (String, String, String, Option<String>);

/// The `role_grant` rows by role. A row naming no known permission or rule
/// is skipped and logged: a permission removed from the code grants nothing.
pub(super) fn role_grants(rows: Vec<(String, String, String)>) -> RoleGrants {
    let mut table = RoleGrants::new();
    for (role_id, name, rule) in rows {
        if let (Some(permission), Some(scope)) = (Permission::named(&name), ScopeRule::parse(&rule)) {
            table.entry(role_id).or_default().push((permission, scope));
        } else {
            tracing::warn!(role_id, permission = name, rule, "role_grant row skipped: unknown permission or rule");
        }
    }
    table
}

/// The grants a user holds through `links` and directly, each with its
/// source. An assigned role grant applies in the link's interest group or,
/// for a link that has none, in the group its title's code names
/// (`by_code`, matched exactly here: the collation folds case). Unknown
/// direct grants are skipped.
pub(super) fn sourced(
    links: &[Link],
    by_code: &HashMap<String, String>,
    table: &RoleGrants,
    direct: Vec<DirectRow>,
) -> Vec<Sourced> {
    let mut held = Vec::new();
    for (link_id, role_id, title, ig) in links {
        let ig = ig.clone().or_else(|| ScopeKind::ig_code(title).and_then(|code| by_code.get(code).cloned()));
        for (permission, rule) in table.get(role_id).into_iter().flatten() {
            let ig = (*rule == ScopeRule::Assigned).then(|| ig.clone()).flatten();
            let because = Because::Link { role_id: role_id.clone(), link_id: link_id.clone() };
            held.push(Sourced { held: Held { permission: *permission, rule: *rule, ig }, because });
        }
    }
    for (id, name, rule, ig) in direct {
        if let (Some(permission), Some(rule)) = (Permission::named(&name), ScopeRule::parse(&rule)) {
            let ig = if rule == ScopeRule::Assigned { ig } else { None };
            held.push(Sourced { held: Held { permission, rule, ig }, because: Because::Direct { id } });
        }
    }
    held
}

#[cfg(test)]
#[path = "permission_source_tests.rs"]
mod tests;
