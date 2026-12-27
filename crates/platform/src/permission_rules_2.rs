//! The second part of the permission table ([`super::RULES`]): companies,
//! mentors, media content, muComics, interns, the career lab and the wave 5
//! admin tools, in `Permission::ALL` order.

use super::{Grant, Rule};
use crate::capability;
use crate::permission::{Permission as P, role};

const ADMINS: &[&str] = &[role::ADMINS];
const STAFF_TOOLS: &[&str] = &[role::ADMINS, role::FELLOW, role::ASSOCIATE];

/// Every `company.*` action but the workspace.
const COMPANIES: Grant = Grant::to(ADMINS, "api/dashboard/company/company_views.py `@role_required([ADMIN])`");
/// Every `mentor.*` action but the workspace and the activity feed.
const MENTORS: Grant = Grant::to(
    ADMINS,
    "api/dashboard/mentor admin_views.py and mentor_views.py `@role_required([ADMIN])` and `RoleType.ADMIN in \
     fetch_role`",
);
/// Every `media_content.*` action but announcing.
const MEDIA: Grant = Grant::to(
    &[role::ADMINS, role::ASSOCIATE, role::IG_LEAD, role::ZONAL_CAMPUS_LEAD, role::DISTRICT_CAMPUS_LEAD],
    "api/dashboard/media_content/views.py `RoleRequired([ADMIN, ASSOCIATE, IG_LEAD, ZONAL_CAMPUS_LEAD, \
     DISTRICT_CAMPUS_LEAD])`",
);
/// Every `error_log.*` action but clearing.
const ERROR_LOGS: Grant = Grant::to(
    &[role::ADMINS, role::FELLOW, role::TECH_TEAM],
    "api/dashboard/error_log/error_view.py `@role_required([ADMIN, FELLOW, TECH_TEAM])`",
);
/// Every `task_report.*` action.
const TASK_REPORTS: Grant =
    Grant::to(&[role::ADMINS, role::FELLOW], "api/dashboard/task_report/views.py `RoleRequired([ADMIN, FELLOW])`");
/// Every `career_lab.*` action.
const CAREER_LAB: Grant = Grant::to(
    &[role::ADMINS, role::ASSOCIATE],
    "api/dashboard/career_lab/career_lab_views.py `@role_required([ADMIN, ASSOCIATE])`",
);
/// Every `voucher.*` action.
const VOUCHERS: Grant = Grant::to(
    STAFF_TOOLS,
    "api/dashboard/karma_voucher/karma_voucher_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])`; \
     `base-template/` too (owner default B-Q5)",
);
/// Every `short_link.*` action.
const SHORT_LINKS: Grant =
    Grant::to(STAFF_TOOLS, "api/url_shortener/url_shortener_view.py `@role_required([ADMIN, FELLOW, ASSOCIATE])`");

/// The rules after `problem_statement.admin`.
pub(super) const PART_2: &[Rule] = &[
    Rule::new(
        P::CompanyWorkspace,
        "company.workspace",
        "The company workspace",
        Grant::to(
            &[role::COMPANY],
            "Company role checks (`role_guarded([COMPANY])` and others); the verified company is checked in the \
                handler",
        ),
    ),
    Rule::new(P::CompanyView, "company.view", "See every company", COMPANIES),
    Rule::new(P::CompanyVerify, "company.verify", "Verify companies", COMPANIES),
    Rule::new(P::CompanyReviewSponsorship, "company.review_sponsorship", "Review IG sponsorship requests", COMPANIES),
    Rule::new(P::CompanyDeactivate, "company.deactivate", "Deactivate and reactivate companies", COMPANIES),
    Rule::new(
        P::MentorWorkspace,
        "mentor.workspace",
        "The mentor workspace",
        Grant::to(
            &[role::MENTOR],
            "api/dashboard/mentor `@role_required([MENTOR])`; the grants are checked in the handler \
                (`mentors::scopes`)",
        ),
    ),
    Rule::new(
        P::MentorActivity,
        "mentor.activity",
        "See the mentor activity feed",
        Grant::to(
            &[role::CAMPUS_LEAD, role::LEAD_ENABLER],
            "api/dashboard/mentor/mentor_views.py `MentorActivityListAPI` `@role_required([MENTOR, CAMPUS_LEAD, \
             LEAD_ENABLER])`; mentors through `mentor.workspace`",
        ),
    ),
    Rule::new(P::MentorView, "mentor.view", "See every mentor", MENTORS),
    Rule::new(P::MentorVerify, "mentor.verify", "Decide mentor applications", MENTORS),
    Rule::new(P::MentorVerifySession, "mentor.verify_session", "Verify mentor sessions", MENTORS),
    Rule::new(P::MentorAssign, "mentor.assign", "Assign mentors", MENTORS),
    Rule::new(P::MentorRevoke, "mentor.revoke", "Revoke mentors and their grants", MENTORS),
    Rule::new(P::MentorDeactivate, "mentor.deactivate", "Deactivate and reactivate mentors", MENTORS),
    Rule::new(P::MediaContentCreate, "media_content.create", "Create media content", MEDIA),
    Rule::new(P::MediaContentEdit, "media_content.edit", "Edit media content", MEDIA),
    Rule::new(P::MediaContentDelete, "media_content.delete", "Delete media content", MEDIA),
    Rule::new(P::MediaContentImport, "media_content.import", "Import media content", MEDIA),
    Rule::new(P::MediaContentExport, "media_content.export", "Export media content", MEDIA),
    Rule::new(
        P::MediaContentAnnounce,
        "media_content.announce",
        "Announce media content",
        Grant::to(
            ADMINS,
            "api/dashboard/media_content/views.py `_can_announce_globally` \
                (`request_has_capability(PUSH_NOTIFICATIONS)`); \
             Office Hours also by a `{code} IGLead` of every tagged IG (owner default H-Q3)",
        )
        .and_ig_leads()
        .or_capability(capability::kind::PUSH_NOTIFICATIONS),
    ),
    Rule::new(
        P::ComicManage,
        "comic.manage",
        "Manage muComics",
        Grant::to(
            ADMINS,
            "api/muComics `JWTUtils.fetch_role` Admins checks (genres, comic create); creator and editor checks also \
             pass (owner defaults H-Q5, H-Q8)",
        ),
    ),
    Rule::new(
        P::ComicModerate,
        "comic.moderate",
        "Moderate muComics comments",
        Grant::to(
            &[role::COMIC_ADMIN, role::ADMINS],
            "api/muComics/comment/admin_views.py `role_required([\"Comic Admin\"])`; Admins added (owner default \
                H-Q4)",
        ),
    ),
    Rule::new(
        P::InternSelf,
        "intern.self",
        "Intern self-service",
        Grant::to(
            &[role::INTERN],
            "api/dashboard/intern `@role_required([INTERN])` (timesheets, monthly reviews, overview, tasks, leave, \
                team \
             members); the handler adds the working membership",
        ),
    ),
    Rule::new(
        P::InternBoard,
        "intern.board",
        "The intern leaderboard and team list",
        Grant::to(
            &[role::INTERN, role::ADMINS],
            "api/dashboard/intern leaderboard_views.py and team_views.py `InternTeamListAPI` \
             `@role_required([INTERN, ADMIN])`",
        ),
    ),
    Rule::new(
        P::InternMinutesRead,
        "intern.minutes_read",
        "Read guild minutes",
        Grant::to(
            &[role::INTERN, role::INTERN_LEAD, role::ADMINS],
            "api/dashboard/intern/minutes/minutes_views.py `get` `@role_required([INTERN, INTERN_LEAD, ADMIN])`; \
             members read their own team only (F-Q4)",
        ),
    ),
    Rule::new(
        P::InternManage,
        "intern.manage",
        "Manage interns",
        Grant::to(
            &[role::ADMINS, role::INTERN_LEAD],
            "api/dashboard/intern/minutes writes `INTERN_LEAD_ROLES` and manage-interns `MANAGE_ROLES` \
             `[ADMIN, INTERN_LEAD]`; a Lead acts on their own team only (`caller_team_id`)",
        ),
    ),
    Rule::new(
        P::InternAdmin,
        "intern.admin",
        "Intern administration",
        Grant::to(
            ADMINS,
            "api/dashboard/manage-interns `@role_required([ADMIN])` and the handlers' \
            `RoleType.ADMIN` branches",
        ),
    ),
    Rule::new(P::CareerLabView, "career_lab.view", "See hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabCreate, "career_lab.create", "Create hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabEdit, "career_lab.edit", "Edit hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabDelete, "career_lab.delete", "Delete hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabImport, "career_lab.import", "Import hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabExport, "career_lab.export", "Export hiring posts", CAREER_LAB),
    Rule::new(
        P::CapabilityManage,
        "capability.manage",
        "Manage capabilities",
        Grant::to(
            ADMINS,
            "api/dashboard/dynamic_management/dynamic_management_view.py `@verified_role_required([ADMIN])`; the \
             `types/` and `roles/` dropdowns too (owner default A-Q5)",
        ),
    )
    .sensitive(),
    Rule::new(P::ErrorLogView, "error_log.view", "See the error logs", ERROR_LOGS),
    Rule::new(P::ErrorLogEdit, "error_log.edit", "Mark errors patched", ERROR_LOGS),
    Rule::new(
        P::ErrorLogClear,
        "error_log.clear",
        "Clear an error log",
        Grant::to(
            ADMINS,
            "api/dashboard/error_log/error_view.py `ClearErrorLogAPI` `@role_required([ADMIN, FELLOW, TECH_TEAM])` \
             (owner default A-Q2: Admins only)",
        ),
    ),
    Rule::new(
        P::DiscordModerate,
        "discord.moderate",
        "The Discord moderation pages",
        Grant::to(
            ADMINS,
            "api/dashboard/discord_moderator/discord_mod_views.py \
            `@capability_required(DISCORD_MODERATION)`",
        )
        .or_capability(capability::kind::DISCORD_MODERATION),
    ),
    Rule::new(P::TaskReportView, "task_report.view", "See task reports", TASK_REPORTS),
    Rule::new(P::TaskReportEdit, "task_report.edit", "Set task report statuses", TASK_REPORTS),
    Rule::new(P::VoucherView, "voucher.view", "See karma vouchers", VOUCHERS),
    Rule::new(P::VoucherCreate, "voucher.create", "Create karma vouchers", VOUCHERS),
    Rule::new(P::VoucherEdit, "voucher.edit", "Edit karma vouchers", VOUCHERS),
    Rule::new(P::VoucherDelete, "voucher.delete", "Delete karma vouchers", VOUCHERS),
    Rule::new(P::VoucherImport, "voucher.import", "Import karma vouchers", VOUCHERS),
    Rule::new(P::VoucherExport, "voucher.export", "Export karma vouchers", VOUCHERS),
    Rule::new(P::ShortLinkView, "short_link.view", "See short links and their analytics", SHORT_LINKS),
    Rule::new(P::ShortLinkCreate, "short_link.create", "Create short links", SHORT_LINKS),
    Rule::new(P::ShortLinkEdit, "short_link.edit", "Edit short links", SHORT_LINKS),
    Rule::new(P::ShortLinkDelete, "short_link.delete", "Delete short links", SHORT_LINKS),
];
