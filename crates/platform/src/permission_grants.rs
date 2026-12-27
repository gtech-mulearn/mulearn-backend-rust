//! Decisions from the grant tables (roles-as-data plan, 4.3 and 4.6).
//!
//! `role_grant` gives a permission to everyone holding a role, `user_grant`
//! to one person. Each grant has a scope rule. What a user may do is every
//! grant they hold, folded per permission into an [`Access`]:
//! - `everywhere` grants it everywhere;
//! - `own_campus`, `own_zone` and `own_district` grant it too: the handler
//!   narrows it to the holder's own college, zone or district, as it does
//!   for campus, zonal and district leads today (plan, D10);
//! - `assigned` grants it in one interest group: the role link's, or the
//!   direct grant's.

use std::collections::{BTreeSet, HashMap};

use super::{Access, Permission, ScopeKind};

impl Permission {
    /// The permission with this stable name, matched exactly: how a name
    /// read from `role_grant` or a request becomes a permission.
    ///
    /// ```
    /// use platform::permission::Permission;
    /// assert_eq!(Permission::named("voucher.create"), Some(Permission::VoucherCreate));
    /// assert_eq!(Permission::named("voucher.manage"), None, "a bundle is not a permission");
    /// ```
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|p| p.name() == name)
    }
}

/// How far a grant reaches (`role_grant.scope_rule`, `user_grant.scope_rule`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScopeRule {
    /// Everywhere.
    Everywhere,
    /// The interest group of the role link (or of the direct grant).
    Assigned,
    /// The holder's own college; the handler narrows to it.
    OwnCampus,
    /// The zone of the holder's own college; the handler narrows to it.
    OwnZone,
    /// The district of the holder's own college; the handler narrows to it.
    OwnDistrict,
}

impl ScopeRule {
    /// Every rule, in the order the database enum lists them.
    pub const ALL: [Self; 5] = [Self::Everywhere, Self::Assigned, Self::OwnCampus, Self::OwnZone, Self::OwnDistrict];

    /// The stored name.
    ///
    /// ```
    /// use platform::permission::ScopeRule;
    /// let names: Vec<&str> = ScopeRule::ALL.iter().map(|r| r.name()).collect();
    /// assert_eq!(names, ["everywhere", "assigned", "own_campus", "own_zone", "own_district"]);
    /// ```
    pub const fn name(self) -> &'static str {
        match self {
            Self::Everywhere => "everywhere",
            Self::Assigned => "assigned",
            Self::OwnCampus => "own_campus",
            Self::OwnZone => "own_zone",
            Self::OwnDistrict => "own_district",
        }
    }

    /// The rule with this stored name, matched exactly.
    ///
    /// ```
    /// use platform::permission::ScopeRule;
    /// assert_eq!(ScopeRule::parse("own_zone"), Some(ScopeRule::OwnZone));
    /// assert_eq!(ScopeRule::parse("Own_Zone"), None);
    /// ```
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|rule| rule.name() == name)
    }

    /// The rule that gives a role of scope `kind` what its title gives
    /// today: everywhere for an unscoped role, the link's group for a group
    /// lead, and the holder's own college, zone or district for campus,
    /// zonal and district leads.
    ///
    /// ```
    /// use platform::permission::{ScopeKind, ScopeRule};
    /// assert_eq!(ScopeRule::for_kind(ScopeKind::None), ScopeRule::Everywhere);
    /// assert_eq!(ScopeRule::for_kind(ScopeKind::Ig), ScopeRule::Assigned);
    /// assert_eq!(ScopeRule::for_kind(ScopeKind::Zone), ScopeRule::OwnZone);
    /// ```
    pub const fn for_kind(kind: ScopeKind) -> Self {
        match kind {
            ScopeKind::None => Self::Everywhere,
            ScopeKind::Ig | ScopeKind::IgCampus => Self::Assigned,
            ScopeKind::Campus => Self::OwnCampus,
            ScopeKind::Zone => Self::OwnZone,
            ScopeKind::District => Self::OwnDistrict,
        }
    }

    /// The rules a grant of `permission` may use on a role of scope `kind`:
    /// `everywhere` when the permission is held unscoped today, and the
    /// role's own rule when the permission is held at that kind today. The
    /// editor refuses any other, so a grant never reaches further than the
    /// handlers can narrow.
    ///
    /// ```
    /// use platform::permission::{Permission, ScopeKind, ScopeRule};
    /// // Campus reads are held on one's own campus only.
    /// assert_eq!(ScopeRule::allowed(Permission::CampusRead, ScopeKind::Campus), [ScopeRule::OwnCampus]);
    /// assert!(ScopeRule::allowed(Permission::CampusRead, ScopeKind::None).is_empty());
    /// // Event creation is held unscoped (Admins) and by group leads.
    /// assert_eq!(ScopeRule::allowed(Permission::EventCreate, ScopeKind::Ig), [ScopeRule::Everywhere, ScopeRule::Assigned]);
    /// ```
    pub fn allowed(permission: Permission, kind: ScopeKind) -> Vec<Self> {
        let scopes = permission.rule().scopes();
        let mut rules = BTreeSet::new();
        if scopes.contains(&ScopeKind::None) {
            rules.insert(Self::Everywhere);
        }
        if kind != ScopeKind::None && scopes.contains(&kind) {
            rules.insert(Self::for_kind(kind));
        }
        rules.into_iter().collect()
    }
}

/// One grant a user holds, through a role link or directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    /// The permission granted.
    pub permission: Permission,
    /// How far it reaches.
    pub rule: ScopeRule,
    /// The interest group of an `assigned` grant; `None` for the others, and
    /// for an assigned grant whose group could not be found (it then grants
    /// nothing).
    pub ig: Option<String>,
}

/// Where a held grant comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Because {
    /// A held link to a role that grants it.
    Link {
        /// The role.
        role_id: String,
        /// The link.
        link_id: String,
    },
    /// A direct grant (`user_grant.id`).
    Direct {
        /// The grant.
        id: String,
    },
}

/// A held grant and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sourced {
    /// The grant.
    pub held: Held,
    /// Its source.
    pub because: Because,
}

/// What a user may do: the grants they hold, folded per permission.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effective(HashMap<Permission, Access>);

impl Effective {
    /// Folds `held`: any grant that is not `assigned` makes the permission
    /// everywhere; assigned grants add their interest groups.
    pub fn from_held(held: impl IntoIterator<Item = Held>) -> Self {
        let mut map: HashMap<Permission, Access> = HashMap::new();
        for grant in held {
            let access = map.entry(grant.permission).or_insert(Access::Nowhere);
            match (grant.rule, grant.ig, &mut *access) {
                (_, _, Access::Everywhere) | (ScopeRule::Assigned, None, _) => {}
                (ScopeRule::Assigned, Some(ig), Access::InIgs(ids)) => {
                    ids.insert(ig);
                }
                (ScopeRule::Assigned, Some(ig), Access::Nowhere) => *access = Access::InIgs(BTreeSet::from([ig])),
                _ => *access = Access::Everywhere,
            }
        }
        map.retain(|_, access| *access != Access::Nowhere);
        Self(map)
    }

    /// Where the user holds `permission`.
    pub fn access(&self, permission: Permission) -> Access {
        self.0.get(&permission).cloned().unwrap_or(Access::Nowhere)
    }

    /// Every permission held, in the catalogue's order.
    pub fn held(&self) -> Vec<(Permission, &Access)> {
        let mut held: Vec<(Permission, &Access)> = self.0.iter().map(|(p, a)| (*p, a)).collect();
        held.sort_by_key(|(p, _)| *p as usize);
        held
    }
}

#[cfg(test)]
#[path = "permission_grants_tests.rs"]
mod tests;
