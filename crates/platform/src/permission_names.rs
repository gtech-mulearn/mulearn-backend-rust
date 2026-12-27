//! The permission names ([`Permission`]): one per guarded action, each
//! with its [`Rule`] at the same position in [`RULES`].

use super::{RULES, Rule};

/// Every permission a handler can ask for. Add one per guarded action, with
/// its [`Rule`] at the same position in [`RULES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    /// See the admin lists of countries, states, zones and districts.
    LocationView,
    /// Create a country, state, zone or district.
    LocationCreate,
    /// Edit a country, state, zone or district.
    LocationEdit,
    /// Delete a country, state, zone or district.
    LocationDelete,
    /// Create a community partner and its IG links.
    CommunityPartnerCreate,
    /// Edit a community partner and its IG links.
    CommunityPartnerEdit,
    /// Delete a community partner, or a per-IG lead's links to it.
    CommunityPartnerDelete,
    /// Team announcements, push campaigns and the team activity log.
    TeamNotifyManage,
    /// Change the push settings.
    PushConfigWrite,
    /// See staff task lists and one task.
    TaskView,
    /// Create a task.
    TaskCreate,
    /// Edit a task.
    TaskEdit,
    /// Delete a task (soft).
    TaskDelete,
    /// Import tasks from a spreadsheet, and download its template.
    TaskImport,
    /// Export the tasks as CSV.
    TaskExport,
    /// See the legacy event list.
    TaskViewEvents,
    /// Create a task type.
    TaskCreateType,
    /// Rename a task type.
    TaskEditType,
    /// Delete a task type no task uses.
    TaskDeleteType,
    /// Review any task (cluster leads review their cluster's IG-lead tasks
    /// by their title).
    TaskReview,
    /// See any task's history (leads see their groups' by their titles).
    TaskViewHistory,
    /// Ask for a new interest group, list and cancel one's requests.
    IgRequest,
    /// Approve, reject or cancel any interest-group request.
    IgReview,
    /// Create interest groups (and upload a new group's image).
    IgCreate,
    /// Activate and deactivate interest groups.
    IgChangeStatus,
    /// Edit interest groups: their fields, leads, mentors and projects. Admins and the
    /// platform IG Lead edit every group, `"{code} IGLead"` only its own.
    IgEdit,
    /// Delete an interest group no one uses.
    IgDelete,
    /// See achievement rules, simulations, audits, the issued log, private holdings and the QSeverse admin lists.
    AchievementView,
    /// Create an achievement or an award rule.
    AchievementCreate,
    /// Edit an achievement or an award rule, and switch a rule on or off.
    AchievementEdit,
    /// Delete an achievement nobody holds.
    AchievementDelete,
    /// Issue achievements by hand, one at a time or from a spreadsheet, and download its template.
    AchievementIssue,
    /// Revoke an issued achievement.
    AchievementRevoke,
    /// The admin user list and any user's detail.
    UserView,
    /// Export every active user as CSV.
    UserExport,
    /// Edit any user.
    UserEdit,
    /// Delete any user.
    UserDelete,
    /// Look up any user by μID (the account lookups); others look up themselves.
    AccountLookup,
    /// Role-link verification: the pending list, its export, verifying and
    /// removing role links.
    RoleVerify,
    /// Organisation-link verification: the pending list and verifying.
    /// Campus Leads act on their own college only (the handler narrows it).
    OrgLinkVerify,
    /// Verify the organisation links of any college, not only one's own.
    OrgLinkVerifyAny,
    /// Read the zonal dashboard of one's own zone.
    ZonalDashboard,
    /// Read the district dashboard of one's own district.
    DistrictDashboard,
    /// Read one's own campus's staff pages (students, execom, chapters, events, analytics).
    /// Approved campus mentors read them too (the handler adds them).
    CampusRead,
    /// Manage one's own campus: transfers, execom, chapters, social links, mentors.
    CampusManage,
    /// See every session of one's campus in any status, with its meeting links.
    CampusViewSessions,
    /// The enabler workspace: one's verified campuses, their summary and notes.
    EnablerWorkspace,
    /// Role administration: role CRUD, the role list and export, users per role, bulk removal.
    RoleManage,
    /// See organisation details, affiliations and departments.
    OrgView,
    /// Create an organisation, affiliation or department.
    OrgCreate,
    /// Edit an organisation, affiliation or department.
    OrgEdit,
    /// Delete an organisation, affiliation or department.
    OrgDelete,
    /// Import organisations from a spreadsheet, and download its template.
    OrgImport,
    /// Export organisations of a type as CSV.
    OrgExport,
    /// List and decide the organisation requests.
    OrgVerify,
    /// Preview and run a merge of one organisation into another.
    OrgMerge,
    /// `transfer/`: merge one organisation into another, also for holders of
    /// the Manage Organization capability.
    OrgTransfer,
    /// Create events and manage one's own (with the event's owners and co-owners); approved mentors and `CampusIGLead` titles are added by the handler.
    EventCreate,
    /// The admin tier of the event review queue, and featuring events.
    EventReview,
    /// See any event as its managers do: the manage detail and list, analytics,
    /// the co-owner and collaborator lists.
    EventViewAny,
    /// Manage any event as its managers do: edit, cancel, publish, co-owners and
    /// collaborators.
    EventManageAny,
    /// Create events as μLearn (organiser type `admin`).
    EventOrganiseAsMulearn,
    /// Organise events for any company or campus: no company or campus check,
    /// and a campus IG event's campus may be chosen.
    EventOrganiseAny,
    /// Create a skill, category or task channel.
    CatalogCreate,
    /// Edit a skill, category or task channel.
    CatalogEdit,
    /// Delete a skill, category or task channel.
    CatalogDelete,
    /// Feature flags and the app version keys.
    SettingsManage,
    /// Every problem statement: create, edit, re-link, publish, delete, remove interactions.
    ProblemStatementAdmin,
    /// Company staff pages; the handler adds the verified company the caller may act for.
    CompanyWorkspace,
    /// See every company: the summary, the list, one company and the IG sponsorship queue.
    CompanyView,
    /// Verify or reject a company.
    CompanyVerify,
    /// Approve or reject a company's IG sponsorship request.
    CompanyReviewSponsorship,
    /// Deactivate and reactivate any company.
    CompanyDeactivate,
    /// The mentor workspace; what a mentor may act on comes from their
    /// active grants (`mentors::scopes`), checked in the handler.
    MentorWorkspace,
    /// The mentor activity feed for campus staff; mentors read it through
    /// [`Permission::MentorWorkspace`].
    MentorActivity,
    /// See every mentor: the review queue, change requests, one application, the roster, the
    /// deactivated list, the admin session list and an application's grants.
    MentorView,
    /// Decide any mentor application.
    MentorVerify,
    /// Verify a mentor session.
    MentorVerifySession,
    /// See the meeting link of every mentorship session.
    MentorViewSessionLinks,
    /// Make users mentors of a tier.
    MentorAssign,
    /// Revoke a mentor's approved applications or an application's grants.
    MentorRevoke,
    /// Deactivate and reactivate any mentor.
    MentorDeactivate,
    /// Create media content (every show).
    MediaContentCreate,
    /// Edit media content (every show, every record).
    MediaContentEdit,
    /// Delete media content (every show, every record).
    MediaContentDelete,
    /// Import media content.
    MediaContentImport,
    /// Export media content.
    MediaContentExport,
    /// Announce new media content: everyone for the three campus shows, the
    /// tagged IGs' learners for Office Hours (a `{code} IGLead` of every tagged IG).
    MediaContentAnnounce,
    /// muComics administration: genres, comic create, and the creator's and editors' powers on every comic.
    ComicManage,
    /// muComics comment moderation: list every comment and remove any.
    ComicModerate,
    /// The intern self-service routes, on the caller's own records.
    InternSelf,
    /// The intern leaderboard and the team list.
    InternBoard,
    /// Read the guild minutes of the caller's own team (Admins: every team).
    InternMinutesRead,
    /// Manage interns; a Lead acts on their own team only, checked in the handler.
    InternManage,
    /// Intern administration: every team, and the Admin-only steps.
    InternAdmin,
    /// See the career lab's hiring posts: the list and one post.
    CareerLabView,
    /// Create a hiring post.
    CareerLabCreate,
    /// Edit a hiring post.
    CareerLabEdit,
    /// Delete a hiring post.
    CareerLabDelete,
    /// Import hiring posts from a spreadsheet.
    CareerLabImport,
    /// Export the hiring posts as CSV.
    CareerLabExport,
    /// Dynamic management: list the capability grants, and the type and role dropdowns.
    CapabilityView,
    /// Grant a capability to a role or user, and re-point a grant.
    CapabilityGrant,
    /// Revoke a capability grant.
    CapabilityRevoke,
    /// See the error logs: the list, the graph, a log file viewed or downloaded.
    ErrorLogView,
    /// Mark an error patched.
    ErrorLogEdit,
    /// Clear a log file of the error-log viewer.
    ErrorLogClear,
    /// The Discord moderation pages: the karma task list, pending counts and
    /// the approvers' leaderboard.
    DiscordModerate,
    /// See the task reports.
    TaskReportView,
    /// Set a task report's status.
    TaskReportEdit,
    /// See the karma vouchers.
    VoucherView,
    /// Create a karma voucher.
    VoucherCreate,
    /// Edit an unclaimed karma voucher.
    VoucherEdit,
    /// Delete an unclaimed karma voucher.
    VoucherDelete,
    /// Import karma vouchers from a spreadsheet, and download its template.
    VoucherImport,
    /// Export the karma vouchers.
    VoucherExport,
    /// See the short links and their analytics.
    ShortLinkView,
    /// Create a short link.
    ShortLinkCreate,
    /// Edit a short link.
    ShortLinkEdit,
    /// Delete a short link.
    ShortLinkDelete,
}

impl Permission {
    /// Every permission, in [`RULES`] order.
    pub const ALL: &[Self] = &[
        Self::LocationView,
        Self::LocationCreate,
        Self::LocationEdit,
        Self::LocationDelete,
        Self::CommunityPartnerCreate,
        Self::CommunityPartnerEdit,
        Self::CommunityPartnerDelete,
        Self::TeamNotifyManage,
        Self::PushConfigWrite,
        Self::TaskView,
        Self::TaskCreate,
        Self::TaskEdit,
        Self::TaskDelete,
        Self::TaskImport,
        Self::TaskExport,
        Self::TaskViewEvents,
        Self::TaskCreateType,
        Self::TaskEditType,
        Self::TaskDeleteType,
        Self::TaskReview,
        Self::TaskViewHistory,
        Self::IgRequest,
        Self::IgReview,
        Self::IgCreate,
        Self::IgChangeStatus,
        Self::IgEdit,
        Self::IgDelete,
        Self::AchievementView,
        Self::AchievementCreate,
        Self::AchievementEdit,
        Self::AchievementDelete,
        Self::AchievementIssue,
        Self::AchievementRevoke,
        Self::UserView,
        Self::UserExport,
        Self::UserEdit,
        Self::UserDelete,
        Self::AccountLookup,
        Self::RoleVerify,
        Self::OrgLinkVerify,
        Self::OrgLinkVerifyAny,
        Self::ZonalDashboard,
        Self::DistrictDashboard,
        Self::CampusRead,
        Self::CampusManage,
        Self::CampusViewSessions,
        Self::EnablerWorkspace,
        Self::RoleManage,
        Self::OrgView,
        Self::OrgCreate,
        Self::OrgEdit,
        Self::OrgDelete,
        Self::OrgImport,
        Self::OrgExport,
        Self::OrgVerify,
        Self::OrgMerge,
        Self::OrgTransfer,
        Self::EventCreate,
        Self::EventReview,
        Self::EventViewAny,
        Self::EventManageAny,
        Self::EventOrganiseAsMulearn,
        Self::EventOrganiseAny,
        Self::CatalogCreate,
        Self::CatalogEdit,
        Self::CatalogDelete,
        Self::SettingsManage,
        Self::ProblemStatementAdmin,
        Self::CompanyWorkspace,
        Self::CompanyView,
        Self::CompanyVerify,
        Self::CompanyReviewSponsorship,
        Self::CompanyDeactivate,
        Self::MentorWorkspace,
        Self::MentorActivity,
        Self::MentorView,
        Self::MentorVerify,
        Self::MentorVerifySession,
        Self::MentorViewSessionLinks,
        Self::MentorAssign,
        Self::MentorRevoke,
        Self::MentorDeactivate,
        Self::MediaContentCreate,
        Self::MediaContentEdit,
        Self::MediaContentDelete,
        Self::MediaContentImport,
        Self::MediaContentExport,
        Self::MediaContentAnnounce,
        Self::ComicManage,
        Self::ComicModerate,
        Self::InternSelf,
        Self::InternBoard,
        Self::InternMinutesRead,
        Self::InternManage,
        Self::InternAdmin,
        Self::CareerLabView,
        Self::CareerLabCreate,
        Self::CareerLabEdit,
        Self::CareerLabDelete,
        Self::CareerLabImport,
        Self::CareerLabExport,
        Self::CapabilityView,
        Self::CapabilityGrant,
        Self::CapabilityRevoke,
        Self::ErrorLogView,
        Self::ErrorLogEdit,
        Self::ErrorLogClear,
        Self::DiscordModerate,
        Self::TaskReportView,
        Self::TaskReportEdit,
        Self::VoucherView,
        Self::VoucherCreate,
        Self::VoucherEdit,
        Self::VoucherDelete,
        Self::VoucherImport,
        Self::VoucherExport,
        Self::ShortLinkView,
        Self::ShortLinkCreate,
        Self::ShortLinkEdit,
        Self::ShortLinkDelete,
    ];

    /// The rule that grants it.
    pub fn rule(self) -> &'static Rule {
        &RULES[self as usize]
    }

    /// The stable name, `module.action`.
    pub fn name(self) -> &'static str {
        self.rule().name
    }
}
