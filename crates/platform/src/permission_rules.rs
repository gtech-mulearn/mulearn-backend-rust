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
];
