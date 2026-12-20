//! The permission table ([`super::RULES`]), one rule per [`Permission`].

use super::{Permission, Rule, role};
use crate::capability;

/// The permission table. Position `i` holds the rule of `Permission::ALL[i]`.
pub const RULES: &[Rule] = &[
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
];
