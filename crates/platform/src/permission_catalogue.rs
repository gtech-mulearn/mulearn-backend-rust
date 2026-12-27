//! The catalogue as the role editor and the tools read it: every permission of
//! [`RULES`] with its area, label, default grant and `sensitive` flag; the
//! bundles that tick every action of a split area (plan, 4.1); and the
//! resource rules that narrow a permission to records its holder is related to
//! (plan, 4.5).
//!
//! `docs/roles/catalogue.json` keeps a copy. A test fails when the copy is
//! stale, so every change to the table shows in review, and the census tool
//! (`tools/roles_census.py`) reads the copy instead of the Rust source.

use serde_json::{Value, json};

use super::{Permission, RULES};

/// A rule that narrows a permission to records its holder is related to:
/// holding the permission opens the pages, and this rule says which records
/// they act on. Resource rules stay in code and are not editable; the editor
/// only explains them.
#[derive(Debug, Clone, Copy)]
pub struct ResourceRule {
    /// Stable name.
    pub name: &'static str,
    /// The permissions it narrows.
    pub narrows: &'static [Permission],
    /// What it decides, for the editor.
    pub rule: &'static str,
    /// Where the code is, from the workspace root.
    pub code: &'static str,
}

/// A preset in the editor: the actions of one area that share a default
/// grant, as split from one permission (`organisation.transfer`, granted
/// more widely, stays out of `organisation.manage`). A bundle keeps the old
/// permission's name, so people who knew `voucher.manage` find it, but code
/// never checks a bundle: handlers ask for one action each.
#[derive(Debug, Clone, Copy)]
pub struct Bundle {
    /// The old permission's name, in its area (`voucher.manage`, `media_content.write`).
    pub name: &'static str,
    /// What the editor shows.
    pub label: &'static str,
    /// The area's actions that share one grant, in table order.
    pub actions: &'static [Permission],
}

/// Every bundle.
pub const BUNDLES: &[Bundle] = &[
    Bundle {
        name: "location.manage",
        label: "Location admin",
        actions: &[
            Permission::LocationView,
            Permission::LocationCreate,
            Permission::LocationEdit,
            Permission::LocationDelete,
        ],
    },
    Bundle {
        name: "community_partner.manage",
        label: "Community partner admin",
        actions: &[
            Permission::CommunityPartnerCreate,
            Permission::CommunityPartnerEdit,
            Permission::CommunityPartnerDelete,
        ],
    },
    Bundle {
        name: "task.manage",
        label: "Task admin",
        actions: &[
            Permission::TaskView,
            Permission::TaskCreate,
            Permission::TaskEdit,
            Permission::TaskDelete,
            Permission::TaskImport,
            Permission::TaskExport,
        ],
    },
    Bundle {
        name: "task.admin",
        label: "Task types and review",
        actions: &[
            Permission::TaskViewEvents,
            Permission::TaskCreateType,
            Permission::TaskEditType,
            Permission::TaskDeleteType,
            Permission::TaskReview,
            Permission::TaskViewHistory,
        ],
    },
    Bundle { name: "ig.admin", label: "Interest group admin", actions: &[Permission::IgReview, Permission::IgDelete] },
    Bundle {
        name: "ig.manage",
        label: "Interest group manager",
        actions: &[Permission::IgCreate, Permission::IgChangeStatus],
    },
    Bundle {
        name: "achievement.manage",
        label: "Achievement admin",
        actions: &[
            Permission::AchievementView,
            Permission::AchievementCreate,
            Permission::AchievementEdit,
            Permission::AchievementDelete,
            Permission::AchievementIssue,
            Permission::AchievementRevoke,
        ],
    },
    Bundle {
        name: "user.manage",
        label: "User admin",
        actions: &[Permission::UserView, Permission::UserExport, Permission::UserEdit, Permission::UserDelete],
    },
    Bundle { name: "role.admin", label: "Role admin", actions: &[Permission::RoleVerify, Permission::RoleManage] },
    Bundle {
        name: "organisation.manage",
        label: "Organisation admin",
        actions: &[
            Permission::OrgView,
            Permission::OrgCreate,
            Permission::OrgEdit,
            Permission::OrgDelete,
            Permission::OrgImport,
            Permission::OrgExport,
            Permission::OrgVerify,
            Permission::OrgMerge,
        ],
    },
    Bundle {
        name: "event.admin",
        label: "Event admin",
        actions: &[
            Permission::EventReview,
            Permission::EventViewAny,
            Permission::EventManageAny,
            Permission::EventOrganiseAny,
        ],
    },
    Bundle {
        name: "catalog.manage",
        label: "Catalog admin",
        actions: &[Permission::CatalogCreate, Permission::CatalogEdit, Permission::CatalogDelete],
    },
    Bundle {
        name: "company.admin",
        label: "Company admin",
        actions: &[
            Permission::CompanyView,
            Permission::CompanyVerify,
            Permission::CompanyReviewSponsorship,
            Permission::CompanyDeactivate,
        ],
    },
    Bundle {
        name: "mentor.admin",
        label: "Mentor admin",
        actions: &[
            Permission::MentorView,
            Permission::MentorVerify,
            Permission::MentorVerifySession,
            Permission::MentorViewSessionLinks,
            Permission::MentorAssign,
            Permission::MentorRevoke,
            Permission::MentorDeactivate,
        ],
    },
    Bundle {
        name: "media_content.write",
        label: "Media content editor",
        actions: &[
            Permission::MediaContentCreate,
            Permission::MediaContentEdit,
            Permission::MediaContentDelete,
            Permission::MediaContentImport,
            Permission::MediaContentExport,
        ],
    },
    Bundle {
        name: "career_lab.manage",
        label: "Career lab admin",
        actions: &[
            Permission::CareerLabView,
            Permission::CareerLabCreate,
            Permission::CareerLabEdit,
            Permission::CareerLabDelete,
            Permission::CareerLabImport,
            Permission::CareerLabExport,
        ],
    },
    Bundle {
        name: "capability.manage",
        label: "Capability admin",
        actions: &[Permission::CapabilityView, Permission::CapabilityGrant, Permission::CapabilityRevoke],
    },
    Bundle {
        name: "error_log.manage",
        label: "Error log reader",
        actions: &[Permission::ErrorLogView, Permission::ErrorLogEdit],
    },
    Bundle {
        name: "task_report.manage",
        label: "Task report admin",
        actions: &[Permission::TaskReportView, Permission::TaskReportEdit],
    },
    Bundle {
        name: "voucher.manage",
        label: "Voucher admin",
        actions: &[
            Permission::VoucherView,
            Permission::VoucherCreate,
            Permission::VoucherEdit,
            Permission::VoucherDelete,
            Permission::VoucherImport,
            Permission::VoucherExport,
        ],
    },
    Bundle {
        name: "short_link.manage",
        label: "Short link admin",
        actions: &[
            Permission::ShortLinkView,
            Permission::ShortLinkCreate,
            Permission::ShortLinkEdit,
            Permission::ShortLinkDelete,
        ],
    },
    Bundle { name: "access.manage", label: "Access admin", actions: &[Permission::AccessView, Permission::AccessEdit] },
];

/// Every resource rule.
pub const RESOURCE_RULES: &[ResourceRule] = &[
    ResourceRule {
        name: "event.managers",
        narrows: &[Permission::EventCreate],
        rule: "An event is managed by whoever created it, its co-owners, and the owners, co-admins and mentors of \
               its organising company.",
        code: "crates/events/src/dash/access.rs",
    },
    ResourceRule {
        name: "mentor.scopes",
        narrows: &[Permission::MentorWorkspace],
        rule: "A mentor acts on the interest groups, campuses and companies of the active grants of their approved \
               applications, while their mentor profile is active.",
        code: "crates/mentors/src/scopes.rs",
    },
    ResourceRule {
        name: "company.actor",
        narrows: &[Permission::CompanyWorkspace],
        rule: "Company pages act for a verified company the caller owns, co-administers or mentors.",
        code: "crates/companies/src/actor.rs",
    },
    ResourceRule {
        name: "intern.team",
        narrows: &[Permission::InternSelf, Permission::InternMinutesRead, Permission::InternManage],
        rule: "An intern acts on their own working membership and reads their own team's minutes; an Intern Lead \
               manages their own team only. Admins act on every team.",
        code: "crates/interns/src/member.rs",
    },
];

/// The catalogue as JSON: what `docs/roles/catalogue.json` holds.
///
/// ```
/// let catalogue = platform::permission::catalogue::json();
/// let voucher = catalogue["permissions"].as_array().unwrap().iter().find(|p| p["name"] == "voucher.view").unwrap();
/// assert_eq!((voucher["area"].as_str(), voucher["sensitive"].as_bool()), (Some("voucher"), Some(false)));
/// let bundle = catalogue["bundles"].as_array().unwrap().iter().find(|b| b["name"] == "voucher.manage").unwrap();
/// assert_eq!(bundle["actions"][0], "voucher.view");
/// ```
pub fn json() -> Value {
    let permissions: Vec<Value> = RULES
        .iter()
        .map(|r| {
            json!({
                "name": r.name,
                "area": r.area(),
                "label": r.label,
                "sensitive": r.sensitive,
                "everywhere": r.grant.everywhere,
                "per_ig_lead": r.grant.per_ig_lead,
                "capability": r.grant.capability,
                "scopes": r.scopes().iter().map(|k| k.name()).collect::<Vec<_>>(),
            })
        })
        .collect();
    let bundles: Vec<Value> = BUNDLES
        .iter()
        .map(|b| {
            let actions: Vec<&str> = b.actions.iter().map(|p| p.name()).collect();
            json!({ "name": b.name, "label": b.label, "actions": actions })
        })
        .collect();
    let resource_rules: Vec<Value> = RESOURCE_RULES
        .iter()
        .map(|r| {
            let narrows: Vec<&str> = r.narrows.iter().map(|p| p.name()).collect();
            json!({ "name": r.name, "narrows": narrows, "rule": r.rule, "code": r.code })
        })
        .collect();
    json!({
        "generated": "from crates/platform/src/permission_rules*.rs and permission_catalogue.rs; \
                      regenerate with MULEARN_RS_BLESS_CATALOGUE=1 cargo test -p platform --lib catalogue",
        "permissions": permissions,
        "bundles": bundles,
        "resource_rules": resource_rules,
    })
}

#[cfg(test)]
#[path = "permission_catalogue_tests.rs"]
mod tests;
