//! The task history: each write stores the task's state before and after it
//! in `system_action_log` (Django's `build_task_snapshot` and
//! `log_task_action`, utils/task_verification.py).

use platform::audit::{self, Action, Entry};
use platform::time::py_isoformat_utc;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::row::TaskRow;

/// Who wrote a task: stored as `new_data.submission_source` on creates and
/// IG-lead writes. `IgLead` is what makes a task an IG-lead task
/// ([`crate::row::IG_LEAD_TASK`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Staff, through the task pages.
    Platform,
    /// An IG lead, through `ig/tasks/`.
    IgLead,
}

impl Source {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Platform => "platform",
            Self::IgLead => "ig_lead",
        }
    }
}

/// The state of `task` with its sorted `skill_ids`, keys in Django's order.
pub fn build(task: &TaskRow, skill_ids: &[String], source: Option<Source>) -> Value {
    let mut snapshot = json!({
        "id": task.id,
        "title": task.title,
        "hashtag": task.hashtag,
        "description": task.description,
        "karma": task.karma,
        "ig_id": task.ig_id,
        "ig_name": task.ig_id.as_ref().and(task.ig_name.as_ref()),
        "ig_category": task.ig_id.as_ref().and(task.ig_category.as_ref()),
        "type_id": task.type_id,
        "level_id": task.level_id,
        "channel_id": task.channel_id,
        "discord_link": task.discord_link,
        "skill_ids": skill_ids,
        "active": task.active,
        "approval_status": task.approval_status,
        "rejection_reason": task.rejection_reason,
        "usage_count": task.usage_count,
        "variable_karma": task.variable_karma,
        "bonus_karma": task.bonus_karma,
        "bonus_time": task.bonus_time.map(py_isoformat_utc),
        "is_deleted": task.is_deleted,
        "requested_by_id": task.requested_by,
        "reviewed_by_admin_id": task.reviewed_by_admin_id,
    });
    if let (Some(source), Some(map)) = (source, snapshot.as_object_mut()) {
        map.insert("submission_source".into(), Value::from(source.as_str()));
    }
    snapshot
}

/// The state of `task` as stored now (its skills read again).
pub async fn of(conn: &mut MySqlConnection, task: &TaskRow, source: Option<Source>) -> sqlx::Result<Value> {
    let skills = task.skill_ids(conn).await?;
    Ok(build(task, &skills, source))
}

/// One history row about `task`. `subject` defaults to the requester, as in
/// Django's `log_task_action`.
pub struct Log<'a> {
    /// What happened.
    pub action: Action,
    /// The task after the write.
    pub task: &'a TaskRow,
    /// Who wrote.
    pub actor: &'a str,
    /// Whom it concerns; `None` is the requester.
    pub subject: Option<&'a str>,
    /// The state before.
    pub old: Option<Value>,
    /// The state after.
    pub new: Option<Value>,
    /// Free text.
    pub remarks: &'a str,
}

/// Writes `log` in the caller's transaction.
pub async fn record(conn: &mut MySqlConnection, log: Log<'_>) -> sqlx::Result<String> {
    audit::record(
        conn,
        Entry {
            action: log.action,
            actor_id: log.actor,
            subject_id: log.subject.or(log.task.requested_by.as_deref()),
            ig_id: log.task.ig_id.as_deref(),
            entity_name: "task_list",
            entity_id: &log.task.id,
            old_data: log.old,
            new_data: log.new,
            remarks: Some(log.remarks.to_owned()),
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::row::sample;

    #[test]
    fn snapshots_keep_djangos_keys_and_formats() {
        let snap = build(&sample(), &["s1".into()], Some(Source::IgLead));
        let keys: Vec<&str> = snap.as_object().map(|m| m.keys().map(String::as_str).collect()).unwrap_or_default();
        assert_eq!(
            keys,
            [
                "id",
                "title",
                "hashtag",
                "description",
                "karma",
                "ig_id",
                "ig_name",
                "ig_category",
                "type_id",
                "level_id",
                "channel_id",
                "discord_link",
                "skill_ids",
                "active",
                "approval_status",
                "rejection_reason",
                "usage_count",
                "variable_karma",
                "bonus_karma",
                "bonus_time",
                "is_deleted",
                "requested_by_id",
                "reviewed_by_admin_id",
                "submission_source",
            ]
        );
        assert_eq!(snap["bonus_time"], "2026-12-01T10:00:00+00:00");
        assert_eq!((&snap["ig_name"], &snap["ig_category"]), (&json!("Web"), &json!("coder")));
        assert_eq!(snap["submission_source"], "ig_lead");
        assert_eq!(build(&sample(), &[], Some(Source::Platform))["submission_source"], "platform");
        assert_eq!(build(&sample(), &[], None).get("submission_source"), None);
    }

    #[test]
    fn a_task_without_an_ig_names_none() {
        let task = TaskRow { ig_id: None, ..sample() };
        let snap = build(&task, &[], None);
        assert_eq!((&snap["ig_name"], &snap["ig_category"]), (&Value::Null, &Value::Null));
    }
}
