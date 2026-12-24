//! One `task_list` row with its interest group, read for a write, a review
//! or a detail page, and the "IG-lead task" test every task route shares.
//!
//! Django marks a task as an IG lead's submission only in the audit log
//! (`utils/task_verification.py:ig_lead_task_filter_q`): a create, update or
//! resubmit row whose `new_data.submission_source` is `ig_lead`, on a task
//! with an IG, no company and no event. [`IG_LEAD_TASK`] is that test as one
//! SQL term on `task_list t`.

use chrono::NaiveDateTime;
use sqlx::MySqlConnection;

/// The audit-log half of the test, as a literal both constants share.
macro_rules! ig_lead_log {
    () => {
        "EXISTS (SELECT 1 FROM system_action_log sal
         WHERE sal.entity_name = 'task_list' AND sal.entity_id = t.id
           AND sal.action_type IN ('TASK_CREATE', 'TASK_UPDATE', 'TASK_RESUBMIT')
           AND JSON_UNQUOTE(JSON_EXTRACT(sal.new_data, '$.submission_source')) = 'ig_lead')"
    };
}

/// The audit-log half of the test, on `task_list t`.
pub const IG_LEAD_LOG: &str = ig_lead_log!();

/// The whole test, on `task_list t`.
pub const IG_LEAD_TASK: &str = concat!(
    "(t.ig_id IS NOT NULL AND t.submitted_by_company_id IS NULL AND t.event_id IS NULL AND ",
    ig_lead_log!(),
    ")"
);

/// A column of the requester's first company (by id), as a subquery on
/// `task_list t`: `first_company!("name")`.
macro_rules! first_company {
    ($col:literal) => {
        concat!(
            "(SELECT fc.",
            $col,
            " FROM company fc WHERE fc.company_user_id = t.requested_by ORDER BY fc.id LIMIT 1)"
        )
    };
}
pub(crate) use first_company;

/// The requester of `task_list t` has a company.
pub const COMPANY_TASK: &str = "EXISTS (SELECT 1 FROM company fc WHERE fc.company_user_id = t.requested_by)";

/// The columns [`TaskRow`] reads, on `task_list t LEFT JOIN interest_group g`.
const COLUMNS: &str = "t.id, t.hashtag, t.discord_link, t.title, t.description, t.karma, t.channel_id, t.type_id,
    t.org_id, t.level_id, t.ig_id, t.active <> 0 AS active, t.variable_karma <> 0 AS variable_karma, t.usage_count,
    t.event, t.bonus_time, t.bonus_karma, t.updated_by, t.updated_at, t.created_by, t.created_at,
    t.is_deleted <> 0 AS is_deleted, t.event_id, t.requested_by, t.requested_at, t.approval_status,
    t.submitted_by_company_id, t.rejection_reason, t.reviewed_by_admin_id, t.reviewed_at,
    g.name AS ig_name, g.category AS ig_category, g.code AS ig_code, g.status AS ig_status";

/// A task and its interest group.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct TaskRow {
    pub id: String,
    pub hashtag: String,
    pub discord_link: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub karma: Option<i32>,
    pub channel_id: Option<String>,
    pub type_id: String,
    pub org_id: Option<String>,
    pub level_id: Option<String>,
    pub ig_id: Option<String>,
    pub active: bool,
    pub variable_karma: bool,
    pub usage_count: Option<i32>,
    pub event: Option<String>,
    pub bonus_time: Option<NaiveDateTime>,
    pub bonus_karma: Option<i32>,
    pub updated_by: String,
    pub updated_at: NaiveDateTime,
    pub created_by: String,
    pub created_at: NaiveDateTime,
    pub is_deleted: bool,
    pub event_id: Option<String>,
    pub requested_by: Option<String>,
    pub requested_at: Option<NaiveDateTime>,
    pub approval_status: String,
    pub submitted_by_company_id: Option<String>,
    pub rejection_reason: Option<String>,
    pub reviewed_by_admin_id: Option<String>,
    pub reviewed_at: Option<NaiveDateTime>,
    pub ig_name: Option<String>,
    pub ig_category: Option<String>,
    pub ig_code: Option<String>,
    pub ig_status: Option<String>,
}

/// Which rows [`load`] may return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Not soft-deleted.
    Live,
    /// Any row, deleted ones included.
    Any,
}

/// The task with this id, its row locked `FOR UPDATE` when `lock` (the task
/// row alone: W2-TSK-18, Django also locked the joined IG and user rows).
pub async fn load(conn: &mut MySqlConnection, id: &str, scope: Scope, lock: bool) -> sqlx::Result<Option<TaskRow>> {
    let live = if scope == Scope::Live { " AND t.is_deleted = 0" } else { "" };
    let lock = if lock { " FOR UPDATE OF t" } else { "" };
    let sql = format!(
        "SELECT {COLUMNS} FROM task_list t LEFT JOIN interest_group g ON g.id = t.ig_id WHERE t.id = ?{live}{lock}"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await
}

impl TaskRow {
    /// Whether the columns allow an IG-lead task (the cheap half of
    /// [`IG_LEAD_TASK`]).
    pub fn may_be_ig_lead_task(&self) -> bool {
        self.ig_id.is_some() && self.submitted_by_company_id.is_none() && self.event_id.is_none()
    }

    /// Whether this task is an IG lead's submission ([`IG_LEAD_TASK`]).
    pub async fn is_ig_lead_task(&self, conn: &mut MySqlConnection) -> sqlx::Result<bool> {
        if !self.may_be_ig_lead_task() {
            return Ok(false);
        }
        let sql = format!("SELECT {IG_LEAD_LOG} FROM task_list t WHERE t.id = ?");
        let found: Option<bool> =
            sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&self.id).fetch_optional(conn).await?;
        Ok(found.unwrap_or(false))
    }

    /// The task's skill ids, sorted as Python sorts text.
    pub async fn skill_ids(&self, conn: &mut MySqlConnection) -> sqlx::Result<Vec<String>> {
        let mut ids: Vec<String> =
            sqlx::query_scalar("SELECT skill_id FROM task_skill_link WHERE task_id = ? AND skill_id IS NOT NULL")
                .bind(&self.id)
                .fetch_all(conn)
                .await?;
        ids.sort_unstable();
        Ok(ids)
    }
}

/// A task for unit tests: approved, live, in IG `ig1` ("Web", cluster "coder").
#[cfg(test)]
pub(crate) fn sample() -> TaskRow {
    let at = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).and_then(|d| d.and_hms_opt(10, 0, 0)).unwrap_or_default();
    TaskRow {
        id: "t1".into(),
        hashtag: "#web".into(),
        discord_link: None,
        title: "Web".into(),
        description: Some("d".into()),
        karma: Some(5),
        channel_id: None,
        type_id: "ty".into(),
        org_id: None,
        level_id: Some("l1".into()),
        ig_id: Some("ig1".into()),
        active: true,
        variable_karma: false,
        usage_count: Some(1),
        event: None,
        bonus_time: Some(at),
        bonus_karma: Some(0),
        updated_by: "u1".into(),
        updated_at: at,
        created_by: "u1".into(),
        created_at: at,
        is_deleted: false,
        event_id: None,
        requested_by: None,
        requested_at: None,
        approval_status: "approved".into(),
        submitted_by_company_id: None,
        rejection_reason: None,
        reviewed_by_admin_id: None,
        reviewed_at: None,
        ig_name: Some("Web".into()),
        ig_category: Some("coder".into()),
        ig_code: Some("WEB".into()),
        ig_status: Some("active".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ig_tasks_without_company_or_event_may_be_ig_lead_tasks() {
        assert!(sample().may_be_ig_lead_task());
        assert!(!TaskRow { ig_id: None, ..sample() }.may_be_ig_lead_task());
        assert!(!TaskRow { submitted_by_company_id: Some("c".into()), ..sample() }.may_be_ig_lead_task());
        assert!(!TaskRow { event_id: Some("e".into()), ..sample() }.may_be_ig_lead_task());
    }

    #[test]
    fn the_whole_test_adds_the_column_checks_to_the_log_half() {
        assert!(IG_LEAD_TASK.contains(IG_LEAD_LOG));
        assert!(
            IG_LEAD_TASK
                .starts_with("(t.ig_id IS NOT NULL AND t.submitted_by_company_id IS NULL AND t.event_id IS NULL")
        );
        assert!(IG_LEAD_LOG.contains("'ig_lead'"));
    }
}
