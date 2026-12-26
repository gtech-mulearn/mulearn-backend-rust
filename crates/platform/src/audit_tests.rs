//! Unit tests of [`super`]: the remarks cut and the stored spellings.

use super::*;

#[test]
fn remarks_are_cut_at_500_characters_not_bytes() {
    let long = "é".repeat(600);
    assert_eq!(clip_remarks(&long).chars().count(), 500);
    assert_eq!(clip_remarks("short"), "short");
    let exact = "a".repeat(500);
    assert_eq!(clip_remarks(&exact), exact);
}

#[test]
fn spellings_match_django() {
    // db/mentor.py SystemActionLog.ActionType; each fits action_type's 25 characters.
    for (a, s) in [
        (Action::TaskCreate, "TASK_CREATE"),
        (Action::TaskResubmit, "TASK_RESUBMIT"),
        (Action::NotifBroadcastDelAll, "NOTIF_BROADCAST_DEL_ALL"),
        (Action::PushConfigUpdate, "PUSH_CONFIG_UPDATE"),
        (Action::UserUpdate, "USER_UPDATE"),
        (Action::UserDelete, "USER_DELETE"),
        (Action::UserExport, "USER_EXPORT"),
        (Action::RoleLinkVerify, "ROLE_LINK_VERIFY"),
        (Action::RoleLinkDelete, "ROLE_LINK_DELETE"),
        (Action::OrgLinkVerify, "ORG_LINK_VERIFY"),
        (Action::RoleCreate, "ROLE_CREATE"),
        (Action::RoleUpdate, "ROLE_UPDATE"),
        (Action::RoleDelete, "ROLE_DELETE"),
        (Action::CampusRoleGrant, "CAMPUS_ROLE_GRANT"),
        (Action::CampusRoleRemove, "CAMPUS_ROLE_REMOVE"),
        (Action::CampusLeadTransfer, "CAMPUS_LEAD_TRANSFER"),
        (Action::OrgCreate, "ORG_CREATE"),
        (Action::OrgUpdate, "ORG_UPDATE"),
        (Action::OrgDelete, "ORG_DELETE"),
        (Action::OrgVerify, "ORG_VERIFY"),
        (Action::EventCreate, "EVENT_CREATE"),
        (Action::EventUpdate, "EVENT_UPDATE"),
        (Action::EventDelete, "EVENT_DELETE"),
        (Action::EventReview, "EVENT_REVIEW"),
        (Action::CircleDelete, "CIRCLE_DELETE"),
        (Action::ProjectDelete, "PROJECT_DELETE"),
        (Action::ProblemStatementDelete, "PROBLEM_STATEMENT_DELETE"),
        (Action::ProblemStatementPublish, "PROBLEM_STATEMENT_PUBLISH"),
        (Action::ChannelCreate, "CHANNEL_CREATE"),
        (Action::ChannelUpdate, "CHANNEL_UPDATE"),
        (Action::ChannelDelete, "CHANNEL_DELETE"),
        (Action::SkillCreate, "SKILL_CREATE"),
        (Action::SkillUpdate, "SKILL_UPDATE"),
        (Action::SkillDelete, "SKILL_DELETE"),
        (Action::CategoryCreate, "CATEGORY_CREATE"),
        (Action::CategoryUpdate, "CATEGORY_UPDATE"),
        (Action::CategoryDelete, "CATEGORY_DELETE"),
        (Action::SettingUpdate, "SETTING_UPDATE"),
        (Action::IgEventApprove, "IG_EVENT_APPROVE"),
        (Action::IgEventReject, "IG_EVENT_REJECT"),
        (Action::CampusEventApprove, "CAMPUS_EVENT_APPROVE"),
        (Action::CampusEventReject, "CAMPUS_EVENT_REJECT"),
        (Action::CompanyEventApprove, "COMPANY_EVENT_APPROVE"),
        (Action::CompanyEventReject, "COMPANY_EVENT_REJECT"),
        (Action::OrgMerge, "ORG_MERGE"),
        (Action::OrgTransfer, "ORG_TRANSFER"),
        (Action::OrgImport, "ORG_IMPORT"),
        (Action::CompanyDeactivated, "COMPANY_DEACTIVATED"),
        (Action::CompanyVerify, "COMPANY_VERIFY"),
        (Action::CompanyReactivated, "COMPANY_REACTIVATED"),
        (Action::CompanyUpdate, "COMPANY_UPDATE"),
        (Action::MentorVerify, "MENTOR_VERIFY"),
        (Action::MentorAppSubmitted, "MENTOR_APP_SUBMITTED"),
        (Action::MentorDeactivate, "MENTOR_DEACTIVATE"),
        (Action::MentorReactivate, "MENTOR_REACTIVATE"),
        (Action::PersonaSwitch, "PERSONA_SWITCH"),
        (Action::MentorRevoke, "MENTOR_REVOKE"),
        (Action::MediaContentCreate, "MEDIA_CONTENT_CREATE"),
        (Action::MediaContentUpdate, "MEDIA_CONTENT_UPDATE"),
        (Action::MediaContentDelete, "MEDIA_CONTENT_DELETE"),
        (Action::MediaContentImport, "MEDIA_CONTENT_IMPORT"),
        (Action::ComicCommentRemove, "COMIC_COMMENT_REMOVE"),
        (Action::InternTimesheetEdit, "INTERN_TIMESHEET_EDIT"),
        (Action::InternTaskUpdate, "INTERN_TASK_UPDATE"),
        (Action::InternLeaveRequest, "INTERN_LEAVE_REQUEST"),
        (Action::InternLeaveReview, "INTERN_LEAVE_REVIEW"),
        (Action::OpportunityPost, "OPPORTUNITY_POST"),
        (Action::PushCampaignSend, "PUSH_CAMPAIGN_SEND"),
        (Action::PushTestSend, "PUSH_TEST_SEND"),
        (Action::CapabilityGrant, "CAPABILITY_GRANT"),
        (Action::CapabilityUpdate, "CAPABILITY_UPDATE"),
        (Action::CapabilityRevoke, "CAPABILITY_REVOKE"),
        (Action::ErrorLogClear, "ERROR_LOG_CLEAR"),
        (Action::TaskReportStatus, "TASK_REPORT_STATUS"),
        (Action::VoucherCreate, "VOUCHER_CREATE"),
        (Action::VoucherUpdate, "VOUCHER_UPDATE"),
        (Action::VoucherDelete, "VOUCHER_DELETE"),
        (Action::VoucherImport, "VOUCHER_IMPORT"),
        (Action::ShortLinkCreate, "SHORT_LINK_CREATE"),
        (Action::ShortLinkUpdate, "SHORT_LINK_UPDATE"),
        (Action::ShortLinkDelete, "SHORT_LINK_DELETE"),
    ] {
        assert_eq!(a.as_str(), s);
        assert!(s.len() <= 25);
    }
}
