//! The second part of the permission table ([`super::RULES`]): companies,
//! mentors, media content, muComics, interns, the career lab and the wave 5
//! admin tools, in `Permission::ALL` order.

use super::{Grant, Rule};
use crate::capability;
use crate::permission::{Permission as P, role};

const ADMINS: &[&str] = &[role::ADMINS];
const STAFF_TOOLS: &[&str] = &[role::ADMINS, role::FELLOW, role::ASSOCIATE];

/// Every `company.*` action but the workspace.
const COMPANIES: Grant = Grant::to(ADMINS);
/// Every `mentor.*` action but the workspace and the activity feed.
const MENTORS: Grant = Grant::to(ADMINS);

/// Dynamic management (meta area: Admins only).
const CAPABILITIES: Grant = Grant::to(ADMINS);
/// Every `media_content.*` action but announcing.
const MEDIA: Grant =
    Grant::to(&[role::ADMINS, role::ASSOCIATE, role::IG_LEAD, role::ZONAL_CAMPUS_LEAD, role::DISTRICT_CAMPUS_LEAD]);
/// Every `error_log.*` action but clearing.
const ERROR_LOGS: Grant = Grant::to(&[role::ADMINS, role::FELLOW, role::TECH_TEAM]);
/// Every `task_report.*` action.
const TASK_REPORTS: Grant = Grant::to(&[role::ADMINS, role::FELLOW]);
/// Every `career_lab.*` action.
const CAREER_LAB: Grant = Grant::to(&[role::ADMINS, role::ASSOCIATE]);
/// Every `voucher.*` action.
const VOUCHERS: Grant = Grant::to(STAFF_TOOLS);
/// Every `short_link.*` action.
const SHORT_LINKS: Grant = Grant::to(STAFF_TOOLS);

/// The rules after `problem_statement.admin`.
pub(super) const PART_2: &[Rule] = &[
    Rule::new(P::CompanyWorkspace, "company.workspace", "The company workspace", Grant::to(&[role::COMPANY])),
    Rule::new(P::CompanyView, "company.view", "See every company", COMPANIES),
    Rule::new(P::CompanyVerify, "company.verify", "Verify companies", COMPANIES),
    Rule::new(P::CompanyReviewSponsorship, "company.review_sponsorship", "Review IG sponsorship requests", COMPANIES),
    Rule::new(P::CompanyDeactivate, "company.deactivate", "Deactivate and reactivate companies", COMPANIES),
    Rule::new(P::MentorWorkspace, "mentor.workspace", "The mentor workspace", Grant::to(&[role::MENTOR])),
    Rule::new(
        P::MentorActivity,
        "mentor.activity",
        "See the mentor activity feed",
        Grant::to(&[role::CAMPUS_LEAD, role::LEAD_ENABLER]),
    ),
    Rule::new(P::MentorView, "mentor.view", "See every mentor", MENTORS),
    Rule::new(P::MentorVerify, "mentor.verify", "Decide mentor applications", MENTORS),
    Rule::new(P::MentorVerifySession, "mentor.verify_session", "Verify mentor sessions", MENTORS),
    Rule::new(
        P::MentorViewSessionLinks,
        "mentor.view_session_links",
        "See the meeting link of every mentorship session",
        MENTORS,
    ),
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
        Grant::to(ADMINS).and_ig_leads().or_capability(capability::kind::PUSH_NOTIFICATIONS),
    ),
    Rule::new(P::ComicManage, "comic.manage", "Manage muComics", Grant::to(ADMINS)),
    Rule::new(
        P::ComicModerate,
        "comic.moderate",
        "Moderate muComics comments",
        Grant::to(&[role::COMIC_ADMIN, role::ADMINS]),
    ),
    Rule::new(P::InternSelf, "intern.self", "Intern self-service", Grant::to(&[role::INTERN])),
    Rule::new(
        P::InternBoard,
        "intern.board",
        "The intern leaderboard and team list",
        Grant::to(&[role::INTERN, role::ADMINS]),
    ),
    Rule::new(
        P::InternMinutesRead,
        "intern.minutes_read",
        "Read guild minutes",
        Grant::to(&[role::INTERN, role::INTERN_LEAD, role::ADMINS]),
    ),
    Rule::new(P::InternManage, "intern.manage", "Manage interns", Grant::to(&[role::ADMINS, role::INTERN_LEAD])),
    Rule::new(P::InternAdmin, "intern.admin", "Intern administration", Grant::to(ADMINS)),
    Rule::new(P::CareerLabView, "career_lab.view", "See hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabCreate, "career_lab.create", "Create hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabEdit, "career_lab.edit", "Edit hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabDelete, "career_lab.delete", "Delete hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabImport, "career_lab.import", "Import hiring posts", CAREER_LAB),
    Rule::new(P::CareerLabExport, "career_lab.export", "Export hiring posts", CAREER_LAB),
    Rule::new(P::CapabilityView, "capability.view", "See capability grants", CAPABILITIES).sensitive(),
    Rule::new(P::CapabilityGrant, "capability.grant", "Grant and re-point capabilities", CAPABILITIES).sensitive(),
    Rule::new(P::CapabilityRevoke, "capability.revoke", "Revoke capabilities", CAPABILITIES).sensitive(),
    Rule::new(P::ErrorLogView, "error_log.view", "See the error logs", ERROR_LOGS),
    Rule::new(P::ErrorLogEdit, "error_log.edit", "Mark errors patched", ERROR_LOGS),
    Rule::new(P::ErrorLogClear, "error_log.clear", "Clear an error log", Grant::to(ADMINS)),
    Rule::new(
        P::DiscordModerate,
        "discord.moderate",
        "The Discord moderation pages",
        Grant::to(ADMINS).or_capability(capability::kind::DISCORD_MODERATION),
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
    Rule::new(P::AccessView, "access.view", "See roles, grants and the access audit", Grant::to(ADMINS)).sensitive(),
    Rule::new(P::AccessEdit, "access.edit", "Change roles, grants and who holds them", Grant::to(ADMINS)).sensitive(),
];
