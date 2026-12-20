//! Notifications about a task to the person who submitted it.

use notify::write::{Note, Outbox};
use sqlx::MySqlConnection;

use crate::row::TaskRow;

/// What to tell the submitter.
pub struct Notice<'a> {
    /// Headline.
    pub title: &'a str,
    /// Body.
    pub description: &'a str,
    /// Where the button leads.
    pub url: Option<&'a str>,
}

/// The requester to tell when `actor` acted on `task`: nobody when there is
/// no requester or the actor is the requester (Django's
/// `notify_task_submitter`).
pub fn recipient<'a>(task: &'a TaskRow, actor: &str) -> Option<&'a str> {
    task.requested_by.as_deref().filter(|r| *r != actor)
}

/// Queues `notice` for the requester of `task`, if [`recipient`] names one.
pub async fn submitter(
    conn: &mut MySqlConnection,
    outbox: &mut Outbox,
    task: &TaskRow,
    actor: &str,
    notice: &Notice<'_>,
) -> sqlx::Result<()> {
    let Some(requester) = recipient(task, actor) else { return Ok(()) };
    let note = Note {
        title: notice.title,
        description: notice.description,
        button: Some("View"),
        url: notice.url,
        created_by: actor,
    };
    outbox.personal(conn, &[requester], &note).await.map(drop)
}

/// The reviewers' page (W2-TSK-10: Django linked a page that does not
/// exist).
pub const REVIEW_PAGE: &str = "/dashboard/management/tasks/task-verification";

/// The reviewers of `cluster` to tell, all but `excluded`: its cluster leads,
/// or the Admins when it has none (verified, active, unrevoked links).
async fn reviewer_ids(conn: &mut MySqlConnection, cluster: &str, excluded: [&str; 3]) -> sqlx::Result<Vec<String>> {
    let lead = format!("{cluster} ClusterIGLead");
    for title in [lead.as_str(), "Admins"] {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT rl.user_id FROM user_role_link rl JOIN role r ON r.id = rl.role_id
             WHERE r.title = ? AND rl.is_active = 1 AND rl.verified = 1 AND rl.revoked_at IS NULL
               AND rl.user_id NOT IN (?, ?, ?) ORDER BY rl.user_id",
        )
        .bind(title)
        .bind(excluded[0])
        .bind(excluded[1])
        .bind(excluded[2])
        .fetch_all(&mut *conn)
        .await?;
        if !ids.is_empty() {
            return Ok(ids);
        }
    }
    Ok(Vec::new())
}

/// The reviewers' note about an IG lead's submission (Django's
/// `notify_cluster_leads_for_task`). W2-TSK-10: "Resubmitted" only when the
/// task came back from a rejection or a change request.
pub fn submission_note(actor_name: &str, task: &TaskRow, resubmitted: bool) -> (&'static str, String) {
    let (title, label) =
        if resubmitted { ("IG Task Resubmitted", "resubmitted") } else { ("New IG Task Pending", "submitted") };
    let ig = task.ig_name.as_deref().unwrap_or_default();
    (title, format!("{actor_name} {label} '{}' ({ig}) for verification.", task.title))
}

/// Queues the reviewers' note about `task`, submitted by `actor`.
pub async fn reviewers(
    conn: &mut MySqlConnection,
    outbox: &mut Outbox,
    task: &TaskRow,
    actor: &str,
    actor_name: &str,
    resubmitted: bool,
) -> sqlx::Result<()> {
    if task.ig_id.is_none() {
        return Ok(());
    }
    let cluster = task.ig_category.as_deref().unwrap_or_default().trim().to_lowercase();
    let requester = task.requested_by.as_deref().unwrap_or(actor);
    let ids = reviewer_ids(conn, &cluster, [actor, &task.created_by, requester]).await?;
    let (title, description) = submission_note(actor_name, task, resubmitted);
    let note =
        Note { title, description: &description, button: Some("Review"), url: Some(REVIEW_PAGE), created_by: actor };
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    outbox.personal(conn, &ids, &note).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::row::sample;

    #[test]
    fn the_reviewers_note_names_the_submission() {
        let mut task = sample();
        task.title = "Build".into();
        task.ig_name = Some("Web".into());
        let (t, d) = submission_note("Asha", &task, false);
        assert_eq!((t, d.as_str()), ("New IG Task Pending", "Asha submitted 'Build' (Web) for verification."));
        let (t, d) = submission_note("Asha", &task, true);
        assert_eq!((t, d.as_str()), ("IG Task Resubmitted", "Asha resubmitted 'Build' (Web) for verification."));
    }

    #[test]
    fn the_requester_is_told_unless_they_acted() {
        let mut task = sample();
        task.requested_by = Some("u1".into());
        assert_eq!(recipient(&task, "u2"), Some("u1"));
        assert_eq!(recipient(&task, "u1"), None);
        task.requested_by = None;
        assert_eq!(recipient(&task, "u2"), None);
    }
}
