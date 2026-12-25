//! Rows in `system_action_log`, the audit trail Django's task, announcement
//! and push pages write (`utils/task_verification.py:log_task_action`,
//! `api/notification/audit.py:record`).
//!
//! A row is written inside the caller's transaction, so the change and its
//! audit row commit or roll back together, as in Django. The `TASK_*` values
//! exist in the column's ENUM only from db-scripts alter 1.99, and the user
//! administration values (`USER_*`, `ROLE_LINK_*`, `ORG_LINK_VERIFY`) only
//! from alter 2.00 (the wave 3 values from 2.02, the wave 4a values from
//! 2.03, `COMPANY_VERIFY`, `COMPANY_REACTIVATED` and `COMPANY_UPDATE` from
//! the wave 4b alter; `COMPANY_DEACTIVATED` and the `MENTOR_*` and
//! `PERSONA_SWITCH` values are Django's own, except `MENTOR_REVOKE`, which
//! comes with the wave 4b mentors alter); without them
//! MySQL (strict mode) refuses the row and the whole write fails.

use chrono::NaiveDateTime;
use serde_json::Value;
use sqlx::mysql::MySqlArguments;
use sqlx::query::Query;
use sqlx::{MySql, MySqlConnection};

/// `system_action_log.remarks` is `VARCHAR(500)`; Django slices to 500 characters.
pub const REMARKS_MAX: usize = 500;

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
        }
    }
}

/// One audit row. `entity_name` names the table the row is about
/// (`task_list`, `broadcast_notification`, ...), `entity_id` its id.
#[derive(Debug)]
pub struct Entry<'a> {
    /// What happened.
    pub action: Action,
    /// Who did it.
    pub actor_id: &'a str,
    /// The user it was done to, if any.
    pub subject_id: Option<&'a str>,
    /// The interest group it concerns, if any.
    pub ig_id: Option<&'a str>,
    /// The table the row is about.
    pub entity_name: &'a str,
    /// That row's id.
    pub entity_id: &'a str,
    /// The state before, as JSON.
    pub old_data: Option<Value>,
    /// The state after, as JSON.
    pub new_data: Option<Value>,
    /// Free text, cut to [`REMARKS_MAX`] characters.
    pub remarks: Option<String>,
}

/// The insert of [`record`] and [`record_many`], before its `VALUES` rows.
const INSERT: &str = "INSERT INTO system_action_log (id, action_type, actor_user_id, subject_user_id, ig_id, \
                      entity_name, entity_id, old_data, new_data, remarks, created_at) VALUES ";

/// One `VALUES` row of [`INSERT`].
const ROW: &str = "(?, ?, ?, ?, ?, ?, ?, CAST(? AS JSON), CAST(? AS JSON), ?, ?)";

/// Rows per statement of [`record_many`]: 11 values a row, far below
/// MySQL's 65,535 placeholders.
pub const MANY_ROWS: usize = 500;

/// Binds one [`ROW`]: `entry` as row `id`, written at `at`.
fn bind<'q>(
    q: Query<'q, MySql, MySqlArguments>,
    id: String,
    entry: &Entry<'_>,
    at: NaiveDateTime,
) -> Query<'q, MySql, MySqlArguments> {
    q.bind(id)
        .bind(entry.action.as_str())
        .bind(entry.actor_id.to_owned())
        .bind(entry.subject_id.map(str::to_owned))
        .bind(entry.ig_id.map(str::to_owned))
        .bind(entry.entity_name.to_owned())
        .bind(entry.entity_id.to_owned())
        .bind(entry.old_data.as_ref().map(Value::to_string))
        .bind(entry.new_data.as_ref().map(Value::to_string))
        .bind(entry.remarks.as_deref().map(|r| clip_remarks(r).to_owned()))
        .bind(at)
}

/// Writes `entry` and returns the new row's id (a hyphenated UUID, as
/// Django's `default=uuid.uuid4` stores it).
pub async fn record(conn: &mut MySqlConnection, entry: Entry<'_>) -> sqlx::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let sql = format!("{INSERT}{ROW}");
    bind(sqlx::query(sqlx::AssertSqlSafe(sql)), id.clone(), &entry, crate::time::now_micros()).execute(conn).await?;
    Ok(id)
}

/// Writes every entry, one multi-row insert per [`MANY_ROWS`], so a change
/// to many rows audits each of them without a query per row. Nothing for
/// no entries.
///
/// # Errors
/// A failed insert.
pub async fn record_many(conn: &mut MySqlConnection, entries: Vec<Entry<'_>>) -> sqlx::Result<()> {
    let at = crate::time::now_micros();
    for chunk in entries.chunks(MANY_ROWS) {
        let sql = format!("{INSERT}{}", crate::sql::repeat_row(ROW, chunk.len()));
        let q = chunk.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, entry| {
            bind(q, uuid::Uuid::new_v4().to_string(), entry, at)
        });
        q.execute(&mut *conn).await?;
    }
    Ok(())
}

/// Python `remarks[:500]`: at most [`REMARKS_MAX`] characters, never a byte cut.
pub fn clip_remarks(text: &str) -> &str {
    match text.char_indices().nth(REMARKS_MAX) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

#[cfg(test)]
mod tests {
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
        ] {
            assert_eq!(a.as_str(), s);
            assert!(s.len() <= 25);
        }
    }
}
