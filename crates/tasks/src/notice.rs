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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::row::sample;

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
