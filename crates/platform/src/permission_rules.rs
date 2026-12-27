//! The permission table ([`super::RULES`]), one [`Rule`] per [`Permission`].
//!
//! A rule names its permission, gives it a label for the role editor, and
//! says who holds it today through a [`Grant`]. The actions split from one
//! area share one `Grant` value, so their default holders cannot drift apart
//! (roles-as-data plan, step 2).
//!
//! The table is written in two parts, this file and `permission_rules_2.rs`,
//! only to keep each file short; [`RULES`] joins them at compile time, in
//! `Permission::ALL` order.

use std::collections::BTreeSet;

use super::{PERMISSION_REQUIRED_MESSAGE, Permission, ROLE_REQUIRED_MESSAGE, ScopeKind, role};
use crate::capability;

#[path = "permission_rules_2.rs"]
mod part_2;
use part_2::PART_2;

/// Who holds a permission today: the default grant the database will start
/// from (roles-as-data plan, step 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grant {
    /// Role titles that grant it everywhere.
    pub everywhere: &'static [&'static str],
    /// Whether `"{code} IGLead"` grants it inside that one interest group.
    pub per_ig_lead: bool,
    /// A dynamic management type ([`crate::capability::kind`]) whose holders have it everywhere.
    pub capability: Option<&'static str>,
}

impl Grant {
    /// Granted everywhere to the holders of `titles`.
    ///
    /// ```
    /// use platform::permission::{Grant, role};
    /// let g = Grant::to(&[role::ADMINS]).and_ig_leads().or_capability("Push Notifications");
    /// assert_eq!((g.everywhere, g.per_ig_lead, g.capability), (&["Admins"][..], true, Some("Push Notifications")));
    /// ```
    pub const fn to(everywhere: &'static [&'static str]) -> Self {
        Self { everywhere, per_ig_lead: false, capability: None }
    }

    /// Also granted to `"{code} IGLead"`, inside that group only.
    #[must_use]
    pub const fn and_ig_leads(self) -> Self {
        Self { per_ig_lead: true, ..self }
    }

    /// Also granted, everywhere, to the holders of the capability `kind`.
    #[must_use]
    pub const fn or_capability(self, kind: &'static str) -> Self {
        Self { capability: Some(kind), ..self }
    }
}

/// One permission of the catalogue.
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    /// The permission.
    pub permission: Permission,
    /// Stable name, `area.action`.
    pub name: &'static str,
    /// What the role editor shows.
    pub label: &'static str,
    /// Who holds it today.
    pub grant: Grant,
    /// Whether holding it lets someone give access (rule 15 of the plan: role,
    /// capability and user management, role verification). Only Admins may
    /// grant a sensitive permission.
    pub sensitive: bool,
}

impl Rule {
    /// A rule that is not sensitive.
    pub const fn new(permission: Permission, name: &'static str, label: &'static str, grant: Grant) -> Self {
        Self { permission, name, label, grant, sensitive: false }
    }

    /// The same rule, marked sensitive.
    #[must_use]
    pub const fn sensitive(self) -> Self {
        Self { sensitive: true, ..self }
    }

    /// The area, the part of the name before the dot.
    ///
    /// ```
    /// use platform::permission::Permission;
    /// assert_eq!(Permission::VoucherView.rule().area(), "voucher");
    /// ```
    pub fn area(&self) -> &'static str {
        self.name.split_once('.').map_or(self.name, |(area, _)| area)
    }

    /// The scope kinds a grant of this rule can carry (plan 4.4), from its
    /// default holders: each title's [`ScopeKind::of_title`], `Ig` when
    /// `"{code} IGLead"` holds it in its group, and `None` for a capability's
    /// holders (they hold it everywhere). Sorted, never empty for a granted rule.
    ///
    /// ```
    /// use platform::permission::{Permission, ScopeKind};
    /// assert_eq!(Permission::VoucherView.rule().scopes(), [ScopeKind::None]);
    /// assert_eq!(Permission::CampusRead.rule().scopes(), [ScopeKind::Campus]);
    /// assert_eq!(Permission::IgEdit.rule().scopes(), [ScopeKind::None, ScopeKind::Ig]);
    /// assert_eq!(Permission::AccountLookup.rule().scopes(), [ScopeKind::None]);
    /// ```
    pub fn scopes(&self) -> Vec<ScopeKind> {
        let mut kinds: BTreeSet<ScopeKind> = self.grant.everywhere.iter().map(|t| ScopeKind::of_title(t)).collect();
        if self.grant.per_ig_lead {
            kinds.insert(ScopeKind::Ig);
        }
        if self.grant.capability.is_some() {
            kinds.insert(ScopeKind::None);
        }
        kinds.into_iter().collect()
    }

    /// Django's 403 text when the caller lacks it.
    pub fn refusal(&self) -> &'static str {
        if self.grant.capability.is_some() { PERMISSION_REQUIRED_MESSAGE } else { ROLE_REQUIRED_MESSAGE }
    }
}

/// The permission table. Position `i` holds the rule of `Permission::ALL[i]`.
pub const RULES: &[Rule] = &join::<{ PART_1.len() + PART_2.len() }>(PART_1, PART_2);

/// `first`, then `second`, as one array (evaluated at compile time).
const fn join<const N: usize>(first: &[Rule], second: &[Rule]) -> [Rule; N] {
    assert!(first.len() + second.len() == N, "N is the length of both parts");
    let mut out = [first[0]; N];
    let mut i = 0;
    while i < N {
        out[i] = if i < first.len() { first[i] } else { second[i - first.len()] };
        i += 1;
    }
    out
}

use Permission as P;

const ADMINS: &[&str] = &[role::ADMINS];
/// Every `location.*` action.
const LOCATIONS: Grant = Grant::to(ADMINS);
/// Every `community_partner.*` action.
const PARTNERS: Grant = Grant::to(&[role::ADMINS, role::ASSOCIATE, role::IG_LEAD]).and_ig_leads();
/// Every `organisation.*` action but the transfer.
const ORGANISATIONS: Grant = Grant::to(ADMINS);
/// Every `task.*` action but the Admins' (`TASK_ADMIN`).
const TASKS: Grant = Grant::to(STAFF_TASKS);
/// The Admins' `task.*` actions: task types, the legacy event list, and any
/// task's review and history.
const TASK_ADMIN: Grant = Grant::to(ADMINS);
/// Every `achievement.*` action.
const ACHIEVEMENTS: Grant = Grant::to(ADMINS).or_capability(capability::kind::ACHIEVEMENT_MANAGEMENT);
/// Every `catalog.*` action.
const CATALOG: Grant = Grant::to(ADMINS);
/// The Admins' reach over every event: Django's manager checks pass an Admin.
const EVENTS_ANY: Grant = Grant::to(ADMINS);
/// Creating events as μLearn: the organizer options' `can_create_as_admin`.
const EVENTS_AS_MULEARN: Grant = Grant::to(&[role::ADMINS, role::ENABLER, role::LEAD_ENABLER]);
/// Organising for any company or campus.
const EVENTS_ANY_ORGANISER: Grant = Grant::to(ADMINS);
const STAFF_TASKS: &[&str] = &[role::ADMINS, role::FELLOW, role::ASSOCIATE];
const EVENT_MANAGERS: &[&str] = &[
    role::ADMINS,
    role::CAMPUS_LEAD,
    role::IG_LEAD,
    role::ZONAL_CAMPUS_LEAD,
    role::DISTRICT_CAMPUS_LEAD,
    role::COMPANY,
    role::ENABLER,
    role::LEAD_ENABLER,
];

/// Creating and switching interest groups: Admins and the platform IG Lead.
const IG_MANAGERS: Grant = Grant::to(&[role::ADMINS, role::IG_LEAD]);

/// Admin user management (meta area: Admins only).
const USERS: Grant = Grant::to(ADMINS);

/// The first part of [`RULES`]: locations to problem statements.
const PART_1: &[Rule] = &[
    Rule::new(P::LocationView, "location.view", "See countries, states, zones and districts", LOCATIONS),
    Rule::new(P::LocationCreate, "location.create", "Create countries, states, zones and districts", LOCATIONS),
    Rule::new(P::LocationEdit, "location.edit", "Edit countries, states, zones and districts", LOCATIONS),
    Rule::new(P::LocationDelete, "location.delete", "Delete countries, states, zones and districts", LOCATIONS),
    Rule::new(P::CommunityPartnerCreate, "community_partner.create", "Create community partners", PARTNERS),
    Rule::new(P::CommunityPartnerEdit, "community_partner.edit", "Edit community partners", PARTNERS),
    Rule::new(P::CommunityPartnerDelete, "community_partner.delete", "Delete community partners", PARTNERS),
    Rule::new(
        P::TeamNotifyManage,
        "team_notify.manage",
        "Send team announcements and push campaigns",
        Grant::to(ADMINS).or_capability(capability::kind::PUSH_NOTIFICATIONS),
    ),
    Rule::new(P::PushConfigWrite, "push_config.write", "Change the push settings", Grant::to(ADMINS)),
    Rule::new(P::TaskView, "task.view", "See staff task lists", TASKS),
    Rule::new(P::TaskCreate, "task.create", "Create tasks", TASKS),
    Rule::new(P::TaskEdit, "task.edit", "Edit tasks", TASKS),
    Rule::new(P::TaskDelete, "task.delete", "Delete tasks", TASKS),
    Rule::new(P::TaskImport, "task.import", "Import tasks", TASKS),
    Rule::new(P::TaskExport, "task.export", "Export tasks", TASKS),
    Rule::new(P::TaskViewEvents, "task.view_events", "See the legacy event list", TASK_ADMIN),
    Rule::new(P::TaskCreateType, "task.create_type", "Create task types", TASK_ADMIN),
    Rule::new(P::TaskEditType, "task.edit_type", "Rename task types", TASK_ADMIN),
    Rule::new(P::TaskDeleteType, "task.delete_type", "Delete task types", TASK_ADMIN),
    Rule::new(P::TaskReview, "task.review", "Review any task", TASK_ADMIN),
    Rule::new(P::TaskViewHistory, "task.view_history", "See any task's history", TASK_ADMIN),
    Rule::new(P::IgRequest, "ig.request", "Ask for new interest groups", Grant::to(&[role::ADMINS, role::COMPANY])),
    Rule::new(P::IgReview, "ig.review", "Review interest group requests", Grant::to(ADMINS)),
    Rule::new(P::IgCreate, "ig.create", "Create interest groups", IG_MANAGERS),
    Rule::new(P::IgChangeStatus, "ig.change_status", "Activate and deactivate interest groups", IG_MANAGERS),
    Rule::new(
        P::IgEdit,
        "ig.edit",
        "Edit interest groups (IG Leads: their own)",
        Grant::to(&[role::ADMINS, role::IG_LEAD]).and_ig_leads(),
    ),
    Rule::new(P::IgDelete, "ig.delete", "Delete an interest group no one uses", Grant::to(ADMINS)),
    Rule::new(P::AchievementView, "achievement.view", "See achievement rules, logs and simulations", ACHIEVEMENTS),
    Rule::new(P::AchievementCreate, "achievement.create", "Create achievements and rules", ACHIEVEMENTS),
    Rule::new(P::AchievementEdit, "achievement.edit", "Edit achievements and rules", ACHIEVEMENTS),
    Rule::new(P::AchievementDelete, "achievement.delete", "Delete achievements", ACHIEVEMENTS),
    Rule::new(P::AchievementIssue, "achievement.issue", "Issue achievements by hand", ACHIEVEMENTS),
    Rule::new(P::AchievementRevoke, "achievement.revoke", "Revoke achievements", ACHIEVEMENTS),
    Rule::new(P::UserView, "user.view", "See users and any user's detail", USERS).sensitive(),
    Rule::new(P::UserExport, "user.export", "Export users", USERS).sensitive(),
    Rule::new(P::UserEdit, "user.edit", "Edit any user", USERS).sensitive(),
    Rule::new(P::UserDelete, "user.delete", "Delete any user", USERS).sensitive(),
    Rule::new(
        P::AccountLookup,
        "account.lookup",
        "Look up any user by μID",
        Grant::to(ADMINS).or_capability(capability::kind::LC_REPORTS),
    ),
    Rule::new(P::RoleVerify, "role.verify", "Verify role links", Grant::to(ADMINS)).sensitive(),
    Rule::new(
        P::OrgLinkVerify,
        "org_link.verify",
        "Verify organisation links",
        Grant::to(&[role::ADMINS, role::CAMPUS_LEAD]),
    ),
    Rule::new(
        P::OrgLinkVerifyAny,
        "org_link.verify_any",
        "Verify organisation links of any college",
        Grant::to(ADMINS),
    ),
    Rule::new(P::ZonalDashboard, "zonal.dashboard", "The zonal dashboard", Grant::to(&[role::ZONAL_CAMPUS_LEAD])),
    Rule::new(
        P::DistrictDashboard,
        "district.dashboard",
        "The district dashboard",
        Grant::to(&[role::DISTRICT_CAMPUS_LEAD]),
    ),
    Rule::new(P::CampusRead, "campus.read", "See one's own campus", Grant::to(role::CAMPUS_STAFF)),
    Rule::new(
        P::CampusManage,
        "campus.manage",
        "Manage one's own campus",
        Grant::to(&[role::CAMPUS_LEAD, role::LEAD_ENABLER]),
    ),
    Rule::new(
        P::CampusViewSessions,
        "campus.view_sessions",
        "See every session of one's campus",
        Grant::to(&[role::ADMINS, role::CAMPUS_LEAD, role::LEAD_ENABLER]),
    ),
    Rule::new(
        P::EnablerWorkspace,
        "enabler.workspace",
        "The enabler workspace",
        Grant::to(&[role::ENABLER, role::LEAD_ENABLER]),
    ),
    Rule::new(P::RoleManage, "role.manage", "Manage roles", Grant::to(ADMINS)).sensitive(),
    Rule::new(P::OrgView, "organisation.view", "See organisations, affiliations and departments", ORGANISATIONS),
    Rule::new(P::OrgCreate, "organisation.create", "Create organisations, affiliations and departments", ORGANISATIONS),
    Rule::new(P::OrgEdit, "organisation.edit", "Edit organisations, affiliations and departments", ORGANISATIONS),
    Rule::new(P::OrgDelete, "organisation.delete", "Delete organisations, affiliations and departments", ORGANISATIONS),
    Rule::new(P::OrgImport, "organisation.import", "Import organisations", ORGANISATIONS),
    Rule::new(P::OrgExport, "organisation.export", "Export organisations", ORGANISATIONS),
    Rule::new(P::OrgVerify, "organisation.verify", "Review organisation requests", ORGANISATIONS),
    Rule::new(P::OrgMerge, "organisation.merge", "Merge organisations", ORGANISATIONS),
    Rule::new(
        P::OrgTransfer,
        "organisation.transfer",
        "Transfer one organisation into another",
        Grant::to(ADMINS).or_capability(capability::kind::MANAGE_ORGANIZATION),
    ),
    Rule::new(
        P::EventCreate,
        "event.create",
        "Create events and manage one's own",
        Grant::to(EVENT_MANAGERS).and_ig_leads(),
    ),
    Rule::new(P::EventReview, "event.review", "Review and feature events", Grant::to(ADMINS)),
    Rule::new(P::EventViewAny, "event.view_any", "See any event as its managers do", EVENTS_ANY),
    Rule::new(P::EventManageAny, "event.manage_any", "Manage any event as its managers do", EVENTS_ANY),
    Rule::new(P::EventOrganiseAsMulearn, "event.organise_as_mulearn", "Create events as μLearn", EVENTS_AS_MULEARN),
    Rule::new(
        P::EventOrganiseAny,
        "event.organise_any",
        "Organise events for any company or campus",
        EVENTS_ANY_ORGANISER,
    ),
    Rule::new(P::CatalogCreate, "catalog.create", "Create skills, categories and task channels", CATALOG),
    Rule::new(P::CatalogEdit, "catalog.edit", "Edit skills, categories and task channels", CATALOG),
    Rule::new(P::CatalogDelete, "catalog.delete", "Delete skills, categories and task channels", CATALOG),
    Rule::new(P::SettingsManage, "settings.manage", "Change feature flags and app versions", Grant::to(ADMINS)),
    Rule::new(P::ProblemStatementAdmin, "problem_statement.admin", "Manage every problem statement", Grant::to(ADMINS)),
];
