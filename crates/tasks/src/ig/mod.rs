//! IG-lead task submissions: `dashboard/ig/tasks/`, `{id}/` and
//! `{id}/history/`.
//!
//! An IG lead (`"{code} IGLead"`, verified, active, unrevoked) submits tasks
//! for the interest groups they lead. A submission is inactive and pending
//! until a reviewer approves it ([`crate::review`]); the lead may edit it
//! (it goes back to pending) or delete it until then.

pub mod form;
pub mod history;
pub mod list;
pub mod view;
pub mod write;

use platform::envelope::{ApiError, ApiResult};
use sqlx::MySqlConnection;

use crate::access::TaskRoles;
use crate::row::{Scope, TaskRow, load};

/// Django's 404 text for a missing task.
pub const NOT_FOUND: &str = "Task not found.";

/// Django's refusal for a task the caller may not `label` (view, edit,
/// delete).
pub fn denied(label: &str) -> ApiError {
    ApiError::Forbidden(format!("You do not have permission to {label} this task."))
}

/// Django's `_get_authorized_task`: the live task `id`, if it is an IG-lead
/// task of an interest group the caller leads; locked `FOR UPDATE` when
/// `lock`.
pub async fn authorized(
    conn: &mut MySqlConnection,
    roles: &TaskRoles,
    id: &str,
    label: &str,
    lock: bool,
) -> ApiResult<TaskRow> {
    if roles.lead_codes().is_empty() {
        return Err(denied(label));
    }
    let task = load(conn, id, Scope::Live, lock).await?.ok_or_else(|| ApiError::NotFoundText(NOT_FOUND.into()))?;
    if task.ig_id.is_none() || !roles.leads(task.ig_code.as_deref()) || !task.is_ig_lead_task(conn).await? {
        return Err(denied(label));
    }
    Ok(task)
}

/// The code of interest group `id`, if there is one.
pub async fn ig_code(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT code FROM interest_group WHERE id = ?").bind(id).fetch_optional(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denials_name_the_action() {
        let ApiError::Forbidden(text) = denied("edit") else { panic!("403 expected") };
        assert_eq!(text, "You do not have permission to edit this task.");
    }
}
