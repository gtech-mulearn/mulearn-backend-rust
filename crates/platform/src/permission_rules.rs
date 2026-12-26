//! The permission table ([`super::RULES`]), one [`Rule`] per [`Permission`].
//!
//! The table is written in two parts, this file and `permission_rules_2.rs`,
//! only to keep each file short; [`RULES`] joins them at compile time, in
//! `Permission::ALL` order.

use super::{PERMISSION_REQUIRED_MESSAGE, Permission, ROLE_REQUIRED_MESSAGE, role};
use crate::capability;

#[path = "permission_rules_2.rs"]
mod part_2;
use part_2::PART_2;

/// What grants one permission today.
#[derive(Debug, Clone, Copy)]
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

impl Rule {
    /// Django's 403 text when the caller lacks it.
    pub fn refusal(&self) -> &'static str {
        if self.capability.is_some() { PERMISSION_REQUIRED_MESSAGE } else { ROLE_REQUIRED_MESSAGE }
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

/// The first part of [`RULES`]: locations to problem statements.
const PART_1: &[Rule] = &[
    Rule {
        permission: Permission::LocationRead,
        name: "location.read",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/location/location_views.py `@role_required([ADMIN])` on `get`",
    },
    Rule {
        permission: Permission::LocationWrite,
        name: "location.write",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/location/location_views.py `@role_required([ADMIN])`",
    },
    Rule {
        permission: Permission::CommunityPartnerWrite,
        name: "community_partner.write",
        everywhere: &[role::ADMINS, role::ASSOCIATE, role::IG_LEAD],
        per_ig_lead: true,
        capability: None,
        django: "api/dashboard/community_partner/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD])`; per-IG leads by ADR 0032",
    },
    Rule {
        permission: Permission::TeamNotifyManage,
        name: "team_notify.manage",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: Some(capability::kind::PUSH_NOTIFICATIONS),
        django: "api/notification and api/push `@capability_required(PUSH_NOTIFICATIONS)`",
    },
    Rule {
        permission: Permission::PushConfigWrite,
        name: "push_config.write",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/push/views.py `@verified_role_required([ADMINS])` on config `patch`",
    },
    Rule {
        permission: Permission::TaskManage,
        name: "task.manage",
        everywhere: &[role::ADMINS, role::FELLOW, role::ASSOCIATE],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/task/dash_task_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])`",
    },
    Rule {
        permission: Permission::TaskAdmin,
        name: "task.admin",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/task/dash_task_view.py `@role_required([ADMIN])`; review and history `is_admin_user`",
    },
    Rule {
        permission: Permission::IgRequest,
        name: "ig.request",
        everywhere: &[role::ADMINS, role::COMPANY],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/ig/dash_ig_view.py `@role_required([ADMIN, COMPANY])` on request `get`, `post`, `delete`",
    },
    Rule {
        permission: Permission::IgReview,
        name: "ig.review",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/ig/dash_ig_view.py `@role_required([ADMIN])` on request `patch`",
    },
    Rule {
        permission: Permission::IgManage,
        name: "ig.manage",
        everywhere: &[role::ADMINS, role::IG_LEAD],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/ig/dash_ig_view.py `@role_required([ADMIN, IG_LEAD])` on create, activate and deactivate",
    },
    Rule {
        permission: Permission::IgDelete,
        name: "ig.delete",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/ig/dash_ig_view.py `@role_required([ADMIN, IG_LEAD])` on delete (owner ruling Q4: Admins only)",
    },
    Rule {
        permission: Permission::AchievementManage,
        name: "achievement.manage",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: Some(capability::kind::ACHIEVEMENT_MANAGEMENT),
        django: "api/dashboard/achievement/achievement_views.py `@capability_required(ACHIEVEMENT_MANAGEMENT)`",
    },
    Rule {
        permission: Permission::UserManage,
        name: "user.manage",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/user/dash_user_views.py `@role_required([ADMIN])` on the user list, `csv/` and `<user_id>/`",
    },
    Rule {
        permission: Permission::RoleVerify,
        name: "role.verify",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/user/dash_user_views.py `@verified_role_required([ADMIN])` on `verification/`",
    },
    Rule {
        permission: Permission::OrgLinkVerify,
        name: "org_link.verify",
        everywhere: &[role::ADMINS, role::CAMPUS_LEAD],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/user/dash_user_views.py `@role_required([ADMIN, CAMPUS_LEAD])` on `unverified-org-links/`; a Campus Lead acts on their own college",
    },
    Rule {
        permission: Permission::ZonalDashboard,
        name: "zonal.dashboard",
        everywhere: &[role::ZONAL_CAMPUS_LEAD],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/zonal/zonal_views.py `@role_required([ZONAL_CAMPUS_LEAD])`; the zone is the caller's verified college's",
    },
    Rule {
        permission: Permission::DistrictDashboard,
        name: "district.dashboard",
        everywhere: &[role::DISTRICT_CAMPUS_LEAD],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/district/district_views.py `@role_required([DISTRICT_CAMPUS_LEAD])`; the district is the caller's verified college's",
    },
    Rule {
        permission: Permission::CampusRead,
        name: "campus.read",
        everywhere: role::CAMPUS_STAFF,
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/campus `campus_staff_required` (Campus Lead, Lead Enabler, Enabler, approved Campus Mentor); own verified college",
    },
    Rule {
        permission: Permission::CampusManage,
        name: "campus.manage",
        everywhere: &[role::CAMPUS_LEAD, role::LEAD_ENABLER],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/campus `@role_required([CAMPUS_LEAD, LEAD_ENABLER])`; own verified college; the lead transfers are the Campus Lead's",
    },
    Rule {
        permission: Permission::EnablerWorkspace,
        name: "enabler.workspace",
        everywhere: &[role::ENABLER, role::LEAD_ENABLER],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/enabler/enabler_views.py `@role_required([ENABLER, LEAD_ENABLER])`",
    },
    Rule {
        permission: Permission::RoleManage,
        name: "role.manage",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/roles/dash_roles_views.py `@role_required([ADMIN])`",
    },
    Rule {
        permission: Permission::OrgManage,
        name: "organisation.manage",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/organisation and api/dashboard/affiliation `@role_required([ADMIN])`",
    },
    Rule {
        permission: Permission::EventCreate,
        name: "event.create",
        everywhere: &[
            role::ADMINS,
            role::CAMPUS_LEAD,
            role::IG_LEAD,
            role::ZONAL_CAMPUS_LEAD,
            role::DISTRICT_CAMPUS_LEAD,
            role::COMPANY,
            role::ENABLER,
            role::LEAD_ENABLER,
        ],
        per_ig_lead: true,
        capability: None,
        django: "api/dashboard/events/manage_views.py `MANAGEABLE_ROLES` and titles ending `IGLead`; Mentor by its approved scopes (checked in the handler, not by this rule) and `CampusIGLead` titles in the handler",
    },
    Rule {
        permission: Permission::EventReview,
        name: "event.review",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/events/admin_views.py `@role_required([ADMIN])`",
    },
    Rule {
        permission: Permission::CatalogManage,
        name: "catalog.manage",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/skill, category and channels `@role_required([ADMIN])`",
    },
    Rule {
        permission: Permission::SettingsManage,
        name: "settings.manage",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/feature/feature_views.py `@role_required([ADMIN])`",
    },
    Rule {
        permission: Permission::ProblemStatementAdmin,
        name: "problem_statement.admin",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "api/dashboard/problem_statement/manage_views.py `role_guarded([ADMIN])`",
    },
];
