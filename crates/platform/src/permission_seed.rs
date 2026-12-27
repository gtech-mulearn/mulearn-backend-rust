//! The first fill of the role columns and grant tables from the code
//! (roles-as-data plan, step 3), and the comparison that proves the tables
//! equal to the code: `mulearn-api roles seed` and `mulearn-api roles check`.
//!
//! [`plan`] is pure: it reads the roles, the capability rows and the
//! interest groups, and returns what the seed writes. [`code_grants`] is the
//! code table expressed as grant rows, which `check` compares with the
//! tables. The writes are in `permission_seed_db.rs`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{Permission, RULES, ScopeKind, ScopeRule, role};

/// What a role is (`role.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RoleKind {
    /// Grants permissions.
    Access,
    /// Data only: boards, ranks and member labels read it.
    Label,
    /// A role the code, the clients or the bot recognise by title: never
    /// renamed or deleted (the roles module's system roles).
    System,
}

impl RoleKind {
    /// The stored name.
    ///
    /// ```
    /// use platform::permission::seed::RoleKind;
    /// assert_eq!([RoleKind::Access, RoleKind::Label, RoleKind::System].map(RoleKind::name), ["access", "label", "system"]);
    /// ```
    pub const fn name(self) -> &'static str {
        match self {
            Self::Access => "access",
            Self::Label => "label",
            Self::System => "system",
        }
    }
}

/// A `role` row as the seed reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleRow {
    /// `role.id`.
    pub id: String,
    /// `role.title`.
    pub title: String,
    /// `role.role_key`; `None` until seeded.
    pub key: Option<String>,
}

/// What the seed reads.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    /// Every role.
    pub roles: Vec<RoleRow>,
    /// `dynamic_role` rows: capability type, role id.
    pub dynamic_roles: Vec<(String, String)>,
    /// `dynamic_user` rows: capability type, user id.
    pub dynamic_users: Vec<(String, String)>,
    /// Role links without an interest group: link id, role id.
    pub unscoped_links: Vec<(String, String)>,
    /// Interest groups: id, code.
    pub igs: Vec<(String, String)>,
}

/// The columns the seed fills on a role that has no key yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleFill {
    /// `role.id`.
    pub id: String,
    /// The stable key.
    pub key: String,
    /// What the role is.
    pub kind: RoleKind,
    /// Where its holders' grants apply.
    pub scope: ScopeKind,
    /// Whether it may never be renamed or deleted.
    pub locked: bool,
}

/// The grants the code gives today, as rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeGrants {
    /// Role grants: (role id, permission) and the rule.
    pub roles: BTreeMap<(String, Permission), ScopeRule>,
    /// Direct grants: (user id, permission) and the capability type behind it.
    pub users: BTreeMap<(String, Permission), String>,
    /// Capability rows of types no rule reads (plan, D9): type and count.
    /// They grant nothing today, so the seed grants nothing for them.
    pub unread: BTreeMap<String, usize>,
    /// Titles a rule names that no role has.
    pub missing_titles: BTreeSet<&'static str>,
}

/// Everything the seed writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seed {
    /// Roles to fill.
    pub roles: Vec<RoleFill>,
    /// Links to scope: link id, interest group id.
    pub link_igs: Vec<(String, String)>,
    /// The grants.
    pub grants: CodeGrants,
}

/// A stable key from a title: lower case, runs of other characters as one
/// `_`, at most 60 characters.
///
/// ```
/// use platform::permission::seed::slug;
/// assert_eq!(slug("Zonal Campus Lead"), "zonal_campus_lead");
/// assert_eq!(slug("AI IGLead"), "ai_iglead");
/// assert_eq!(slug("  R&D -- Team "), "r_d_team");
/// assert_eq!(slug("Ünïcode"), "n_code");
/// ```
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let mut out: String = out.trim_end_matches('_').chars().take(60).collect();
    if out.is_empty() {
        out.push_str("role");
    }
    out.trim_end_matches('_').to_owned()
}

/// The kind, scope kind and lock of a role made outside the editor (the
/// groups module's three roles of a group), by the seed's rules: a system
/// title is a locked system role, an interest group's member label a label
/// (so it never takes grants), anything else an access role; the scope kind
/// follows the title.
///
/// ```
/// use platform::permission::ScopeKind;
/// use platform::permission::seed::{RoleKind, shape};
/// assert_eq!(shape("WEB IGLead", false, Some("x")), (RoleKind::System, ScopeKind::Ig, true));
/// assert_eq!(shape("WEB CampusIGLead", false, None), (RoleKind::System, ScopeKind::IgCampus, true));
/// assert_eq!(shape("Web", false, Some("Web Interest Group Member")), (RoleKind::Label, ScopeKind::None, false));
/// assert_eq!(shape("Web", true, Some("Web Interest Group Member")), (RoleKind::Access, ScopeKind::None, false));
/// assert_eq!(shape("Judges", false, None), (RoleKind::Access, ScopeKind::None, false));
/// ```
pub fn shape(title: &str, execom: bool, description: Option<&str>) -> (RoleKind, ScopeKind, bool) {
    if is_system(title) {
        (RoleKind::System, ScopeKind::of_title(title), true)
    } else if role::is_member_label(execom, title, description) {
        (RoleKind::Label, ScopeKind::of_title(title), false)
    } else {
        (RoleKind::Access, ScopeKind::of_title(title), false)
    }
}

/// Whether `title` is a system role's title: a fixed title or an interest
/// group role's, compared without case as the roles module reserves them.
///
/// ```
/// use platform::permission::seed::is_system;
/// assert!(is_system("Admins") && is_system("campus lead") && is_system("AI IGLead") && is_system("X ClusterIGLead"));
/// assert!(!is_system("Web Development") && !is_system(" IGLead"));
/// ```
pub fn is_system(title: &str) -> bool {
    let lower = title.to_lowercase();
    role::FIXED.iter().any(|fixed| fixed.to_lowercase() == lower)
        || [
            role::PER_IG_LEAD_SUFFIX,
            role::IG_CAMPUS_LEAD_SUFFIX,
            role::IG_CAMPUS_COLEAD_SUFFIX,
            role::LEGACY_IG_CAMPUS_LEAD_SUFFIX,
            role::CLUSTER_LEAD_SUFFIX,
        ]
        .iter()
        .any(|suffix| lower.strip_suffix(&suffix.to_lowercase()).is_some_and(|code| !code.is_empty()))
}

/// The code table and the capability rows as grant rows, for `roles`:
/// a title the rule names grants with its kind's rule
/// ([`ScopeRule::for_kind`]); a `"{code} IGLead"` role grants per-group
/// rules in its group; a capability row grants its rules everywhere, to its
/// role or to its user. Titles match exactly, as the checks compare them.
pub fn code_grants(
    roles: &[RoleRow],
    dynamic_roles: &[(String, String)],
    dynamic_users: &[(String, String)],
) -> CodeGrants {
    let by_title: HashMap<&str, &str> = roles.iter().map(|r| (r.title.as_str(), r.id.as_str())).collect();
    let group_leads: Vec<&str> =
        roles.iter().filter(|r| ScopeKind::of_title(&r.title) == ScopeKind::Ig).map(|r| r.id.as_str()).collect();
    let mut grants = CodeGrants::default();
    for rule in RULES {
        for title in rule.grant.everywhere {
            match by_title.get(title) {
                Some(id) => {
                    let scope = ScopeRule::for_kind(ScopeKind::of_title(title));
                    grants.roles.entry(((*id).to_owned(), rule.permission)).or_insert(scope);
                }
                None => {
                    grants.missing_titles.insert(title);
                }
            }
        }
        if rule.grant.per_ig_lead {
            for id in &group_leads {
                grants.roles.entry(((*id).to_owned(), rule.permission)).or_insert(ScopeRule::Assigned);
            }
        }
    }
    let read: BTreeSet<&str> = RULES.iter().filter_map(|r| r.grant.capability).collect();
    for (kind, role_id) in dynamic_roles {
        if !read.contains(kind.as_str()) {
            *grants.unread.entry(kind.clone()).or_default() += 1;
            continue;
        }
        for rule in RULES.iter().filter(|r| r.grant.capability == Some(kind.as_str())) {
            grants.roles.entry((role_id.clone(), rule.permission)).or_insert(ScopeRule::Everywhere);
        }
    }
    for (kind, user_id) in dynamic_users {
        if !read.contains(kind.as_str()) {
            *grants.unread.entry(kind.clone()).or_default() += 1;
            continue;
        }
        for rule in RULES.iter().filter(|r| r.grant.capability == Some(kind.as_str())) {
            grants.users.entry((user_id.clone(), rule.permission)).or_insert_with(|| kind.clone());
        }
    }
    grants
}

/// What the seed writes for `inputs`: the columns of every role without a
/// key, the interest group of every unscoped group-lead link whose title's
/// code names one (matched exactly), and the code's grants.
pub fn plan(inputs: &Inputs) -> Seed {
    let grants = code_grants(&inputs.roles, &inputs.dynamic_roles, &inputs.dynamic_users);
    let granting: BTreeSet<&str> = grants.roles.keys().map(|(id, _)| id.as_str()).collect();
    let mut taken: BTreeSet<String> = inputs.roles.iter().filter_map(|r| r.key.clone()).collect();
    let mut roles = Vec::new();
    for row in inputs.roles.iter().filter(|r| r.key.is_none()) {
        let base = slug(&row.title);
        let key = (1..=taken.len() + 1)
            .map(|n| if n == 1 { base.clone() } else { format!("{base}_{n}") })
            .find(|k| !taken.contains(k));
        // One of taken.len() + 1 candidates is always free.
        let key = key.unwrap_or(base);
        taken.insert(key.clone());
        let kind = if is_system(&row.title) {
            RoleKind::System
        } else if granting.contains(row.id.as_str()) {
            RoleKind::Access
        } else {
            RoleKind::Label
        };
        let scope = ScopeKind::of_title(&row.title);
        roles.push(RoleFill { id: row.id.clone(), key, kind, scope, locked: kind == RoleKind::System });
    }
    let titles: HashMap<&str, &str> = inputs.roles.iter().map(|r| (r.id.as_str(), r.title.as_str())).collect();
    let igs: HashMap<&str, &str> = inputs.igs.iter().map(|(id, code)| (code.as_str(), id.as_str())).collect();
    let link_igs = inputs
        .unscoped_links
        .iter()
        .filter_map(|(link, role_id)| {
            let code = ScopeKind::ig_code(titles.get(role_id.as_str())?)?;
            Some((link.clone(), (*igs.get(code)?).to_owned()))
        })
        .collect();
    Seed { roles, link_igs, grants }
}

#[path = "permission_seed_db.rs"]
mod db;
pub use db::{Applied, Differences, apply, compare, differences, read};

#[cfg(test)]
#[path = "permission_seed_tests.rs"]
mod tests;
