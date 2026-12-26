//! The `action_type` values Rust writes ([`Action`], Django's
//! `SystemActionLog.ActionType` spellings).
//!
//! Each value must exist in the column's ENUM, or MySQL (strict mode)
//! refuses the row and the whole write fails. Rust's own values come with
//! db-scripts alters: `TASK_CREATE`, `TASK_UPDATE`, `TASK_RESUBMIT` and
//! `TASK_DELETE` with 1.99; `USER_*`, `ROLE_LINK_*` and `ORG_LINK_VERIFY`
//! with 2.00; the role, campus role and organisation values with 2.02; the
//! event, circle, project, problem statement, channel, skill, category and
//! setting values with 2.03; `ORG_MERGE`, `ORG_TRANSFER` and `ORG_IMPORT`
//! with 2.04; `COMPANY_VERIFY`, `COMPANY_REACTIVATED` and `COMPANY_UPDATE`
//! with 2.05; `MENTOR_REVOKE` with 2.06; `MEDIA_CONTENT_*` and
//! `COMIC_COMMENT_REMOVE` with 2.07; `CAPABILITY_*`, `ERROR_LOG_CLEAR`,
//! `TASK_REPORT_STATUS`, `VOUCHER_*` and `SHORT_LINK_*` (wave 5a) with 2.08.
//! Every other value is Django's own. Values are appended to the ENUM, never
//! inserted, so an alter changes only the table's metadata.

/// The `action_type` values Rust writes (`SystemActionLog.ActionType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// A task created (staff or IG lead).
    TaskCreate,
    /// A task edited.
    TaskUpdate,
    /// A rejected IG-lead task edited and sent for review again.
    TaskResubmit,
    /// A task soft-deleted.
    TaskDelete,
    /// A task approved or rejected.
    TaskReview,
    /// An announcement created.
    NotifBroadcastCreate,
    /// An announcement sent to everyone.
    NotifBroadcastSend,
    /// An announcement edited.
    NotifBroadcastUpdate,
    /// An announcement deleted.
    NotifBroadcastDelete,
    /// Every announcement deleted.
    NotifBroadcastDelAll,
    /// A push campaign created.
    PushCampaignCreate,
    /// A push campaign cancelled.
    PushCampaignCancel,
    /// The push settings changed.
    PushConfigUpdate,
    /// An Admin edited a user.
    UserUpdate,
    /// An Admin deleted (soft-deleted) a user.
    UserDelete,
    /// An Admin exported users or role requests.
    UserExport,
    /// A role link verified or un-verified.
    RoleLinkVerify,
    /// A role link removed.
    RoleLinkDelete,
    /// An organisation link verified or un-verified.
    OrgLinkVerify,
    /// A role created.
    RoleCreate,
    /// A role renamed or its description changed.
    RoleUpdate,
    /// A role deleted.
    RoleDelete,
    /// A campus role (executive committee, mentor) granted.
    CampusRoleGrant,
    /// A campus role removed.
    CampusRoleRemove,
    /// The Campus Lead, Lead Enabler or a campus IG role handed to another member.
    CampusLeadTransfer,
    /// An organisation, affiliation or department created (`entity_name` says which).
    OrgCreate,
    /// An organisation, affiliation or department edited.
    OrgUpdate,
    /// An organisation, affiliation or department deleted.
    OrgDelete,
    /// An organisation request approved or rejected.
    OrgVerify,
    /// An event created.
    EventCreate,
    /// An event edited, cancelled, featured or its co-owners and collaborators changed.
    EventUpdate,
    /// An event deleted.
    EventDelete,
    /// An event approved or rejected at any review tier.
    EventReview,
    /// A learning circle deleted.
    CircleDelete,
    /// A project deleted.
    ProjectDelete,
    /// A problem statement deleted.
    ProblemStatementDelete,
    /// A problem statement published or unpublished.
    ProblemStatementPublish,
    /// A task channel created.
    ChannelCreate,
    /// A task channel edited.
    ChannelUpdate,
    /// A task channel deleted.
    ChannelDelete,
    /// A skill created.
    SkillCreate,
    /// A skill edited.
    SkillUpdate,
    /// A skill deleted.
    SkillDelete,
    /// A category created.
    CategoryCreate,
    /// A category edited.
    CategoryUpdate,
    /// A category deleted.
    CategoryDelete,
    /// A feature flag or app version key changed.
    SettingUpdate,
    /// A mentor approved an IG event (Django's mentor tier).
    IgEventApprove,
    /// A mentor rejected an IG event.
    IgEventReject,
    /// A campus lead or enabler approved a campus event.
    CampusEventApprove,
    /// A campus lead or enabler rejected a campus event.
    CampusEventReject,
    /// A company owner (or an Admin for them) approved a company event.
    CompanyEventApprove,
    /// A company owner (or an Admin for them) rejected a company event.
    CompanyEventReject,
    /// An organisation merged into another (`merge_organizations/`).
    OrgMerge,
    /// An organisation transferred into another (`transfer/`).
    OrgTransfer,
    /// An organisation created by an import (`import/`).
    OrgImport,
    /// A company deactivated (by its owner, an Admin or a role removal).
    CompanyDeactivated,
    /// A company registration verified or rejected.
    CompanyVerify,
    /// A deactivated company reactivated.
    CompanyReactivated,
    /// A verified company's legal details changed.
    CompanyUpdate,
    /// A mentor application approved or rejected, a nomination or an Admin assignment.
    MentorVerify,
    /// A mentor application submitted (an affiliation change).
    MentorAppSubmitted,
    /// A mentor profile deactivated by an Admin.
    MentorDeactivate,
    /// A deactivated mentor profile reactivated.
    MentorReactivate,
    /// A switch between the learner and mentor personas.
    PersonaSwitch,
    /// A mentor application's grants revoked (`GRANT_REVOKED`).
    MentorRevoke,
    /// A media-content record created (any show).
    MediaContentCreate,
    /// A media-content record edited.
    MediaContentUpdate,
    /// A media-content record deleted (soft).
    MediaContentDelete,
    /// A media-content record created by a CSV import.
    MediaContentImport,
    /// A muComics comment removed by a moderator.
    ComicCommentRemove,
    /// An intern edited a submitted timesheet.
    InternTimesheetEdit,
    /// An intern changed a task's status or output link.
    InternTaskUpdate,
    /// An intern requested leave.
    InternLeaveRequest,
    /// A Lead or Admin approved or rejected a leave request.
    InternLeaveReview,
    /// A mentor opportunity created or published.
    OpportunityPost,
    /// A push campaign started sending.
    PushCampaignSend,
    /// A test push sent to the sender's own devices.
    PushTestSend,
    /// A dynamic management capability granted to a role or a user.
    CapabilityGrant,
    /// A capability grant re-pointed to another role or user.
    CapabilityUpdate,
    /// A capability grant revoked.
    CapabilityRevoke,
    /// A log file of the error-log viewer cleared.
    ErrorLogClear,
    /// A task report's status changed.
    TaskReportStatus,
    /// A karma voucher created.
    VoucherCreate,
    /// A karma voucher edited.
    VoucherUpdate,
    /// A karma voucher deleted.
    VoucherDelete,
    /// A karma voucher created by an import.
    VoucherImport,
    /// A short link created.
    ShortLinkCreate,
    /// A short link edited.
    ShortLinkUpdate,
    /// A short link deleted.
    ShortLinkDelete,
}

impl Action {
    /// The stored spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TaskCreate => "TASK_CREATE",
            Self::TaskUpdate => "TASK_UPDATE",
            Self::TaskResubmit => "TASK_RESUBMIT",
            Self::TaskDelete => "TASK_DELETE",
            Self::TaskReview => "TASK_REVIEW",
            Self::NotifBroadcastCreate => "NOTIF_BROADCAST_CREATE",
            Self::NotifBroadcastSend => "NOTIF_BROADCAST_SEND",
            Self::NotifBroadcastUpdate => "NOTIF_BROADCAST_UPDATE",
            Self::NotifBroadcastDelete => "NOTIF_BROADCAST_DELETE",
            Self::NotifBroadcastDelAll => "NOTIF_BROADCAST_DEL_ALL",
            Self::PushCampaignCreate => "PUSH_CAMPAIGN_CREATE",
            Self::PushCampaignCancel => "PUSH_CAMPAIGN_CANCEL",
            Self::PushConfigUpdate => "PUSH_CONFIG_UPDATE",
            Self::UserUpdate => "USER_UPDATE",
            Self::UserDelete => "USER_DELETE",
            Self::UserExport => "USER_EXPORT",
            Self::RoleLinkVerify => "ROLE_LINK_VERIFY",
            Self::RoleLinkDelete => "ROLE_LINK_DELETE",
            Self::OrgLinkVerify => "ORG_LINK_VERIFY",
            Self::RoleCreate => "ROLE_CREATE",
            Self::RoleUpdate => "ROLE_UPDATE",
            Self::RoleDelete => "ROLE_DELETE",
            Self::CampusRoleGrant => "CAMPUS_ROLE_GRANT",
            Self::CampusRoleRemove => "CAMPUS_ROLE_REMOVE",
            Self::CampusLeadTransfer => "CAMPUS_LEAD_TRANSFER",
            Self::OrgCreate => "ORG_CREATE",
            Self::OrgUpdate => "ORG_UPDATE",
            Self::OrgDelete => "ORG_DELETE",
            Self::OrgVerify => "ORG_VERIFY",
            Self::EventCreate => "EVENT_CREATE",
            Self::EventUpdate => "EVENT_UPDATE",
            Self::EventDelete => "EVENT_DELETE",
            Self::EventReview => "EVENT_REVIEW",
            Self::CircleDelete => "CIRCLE_DELETE",
            Self::ProjectDelete => "PROJECT_DELETE",
            Self::ProblemStatementDelete => "PROBLEM_STATEMENT_DELETE",
            Self::ProblemStatementPublish => "PROBLEM_STATEMENT_PUBLISH",
            Self::ChannelCreate => "CHANNEL_CREATE",
            Self::ChannelUpdate => "CHANNEL_UPDATE",
            Self::ChannelDelete => "CHANNEL_DELETE",
            Self::SkillCreate => "SKILL_CREATE",
            Self::SkillUpdate => "SKILL_UPDATE",
            Self::SkillDelete => "SKILL_DELETE",
            Self::CategoryCreate => "CATEGORY_CREATE",
            Self::CategoryUpdate => "CATEGORY_UPDATE",
            Self::CategoryDelete => "CATEGORY_DELETE",
            Self::SettingUpdate => "SETTING_UPDATE",
            Self::IgEventApprove => "IG_EVENT_APPROVE",
            Self::IgEventReject => "IG_EVENT_REJECT",
            Self::CampusEventApprove => "CAMPUS_EVENT_APPROVE",
            Self::CampusEventReject => "CAMPUS_EVENT_REJECT",
            Self::CompanyEventApprove => "COMPANY_EVENT_APPROVE",
            Self::CompanyEventReject => "COMPANY_EVENT_REJECT",
            Self::OrgMerge => "ORG_MERGE",
            Self::OrgTransfer => "ORG_TRANSFER",
            Self::OrgImport => "ORG_IMPORT",
            Self::CompanyDeactivated => "COMPANY_DEACTIVATED",
            Self::CompanyVerify => "COMPANY_VERIFY",
            Self::CompanyReactivated => "COMPANY_REACTIVATED",
            Self::CompanyUpdate => "COMPANY_UPDATE",
            Self::MentorVerify => "MENTOR_VERIFY",
            Self::MentorAppSubmitted => "MENTOR_APP_SUBMITTED",
            Self::MentorDeactivate => "MENTOR_DEACTIVATE",
            Self::MentorReactivate => "MENTOR_REACTIVATE",
            Self::PersonaSwitch => "PERSONA_SWITCH",
            Self::MentorRevoke => "MENTOR_REVOKE",
            Self::MediaContentCreate => "MEDIA_CONTENT_CREATE",
            Self::MediaContentUpdate => "MEDIA_CONTENT_UPDATE",
            Self::MediaContentDelete => "MEDIA_CONTENT_DELETE",
            Self::MediaContentImport => "MEDIA_CONTENT_IMPORT",
            Self::ComicCommentRemove => "COMIC_COMMENT_REMOVE",
            Self::InternTimesheetEdit => "INTERN_TIMESHEET_EDIT",
            Self::InternTaskUpdate => "INTERN_TASK_UPDATE",
            Self::InternLeaveRequest => "INTERN_LEAVE_REQUEST",
            Self::InternLeaveReview => "INTERN_LEAVE_REVIEW",
            Self::OpportunityPost => "OPPORTUNITY_POST",
            Self::PushCampaignSend => "PUSH_CAMPAIGN_SEND",
            Self::PushTestSend => "PUSH_TEST_SEND",
            Self::CapabilityGrant => "CAPABILITY_GRANT",
            Self::CapabilityUpdate => "CAPABILITY_UPDATE",
            Self::CapabilityRevoke => "CAPABILITY_REVOKE",
            Self::ErrorLogClear => "ERROR_LOG_CLEAR",
            Self::TaskReportStatus => "TASK_REPORT_STATUS",
            Self::VoucherCreate => "VOUCHER_CREATE",
            Self::VoucherUpdate => "VOUCHER_UPDATE",
            Self::VoucherDelete => "VOUCHER_DELETE",
            Self::VoucherImport => "VOUCHER_IMPORT",
            Self::ShortLinkCreate => "SHORT_LINK_CREATE",
            Self::ShortLinkUpdate => "SHORT_LINK_UPDATE",
            Self::ShortLinkDelete => "SHORT_LINK_DELETE",
        }
    }
}
