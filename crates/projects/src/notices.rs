//! In-app notifications of this crate's writes (Django's
//! `NotificationUtils.insert_notification`): personal rows with no button
//! or link, written after the write commits and best effort, as Django's
//! `notify_*` helpers are: a failure is logged and never fails the write.

use notify::write::{Note, Outbox};

use crate::ProjectsState;

/// One personal notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// The recipient.
    pub to: String,
    /// `title` (cut to 50 characters by the writer).
    pub title: String,
    /// `description` (cut to 200).
    pub description: String,
}

/// The notices that reach someone other than `actor`: Django skips a
/// recipient who did the action.
///
/// ```
/// use projects::notices::{Notice, for_others};
/// let n = |to: &str| Notice { to: to.into(), title: "t".into(), description: "d".into() };
/// assert_eq!(for_others(vec![n("me"), n("you")], "me"), [n("you")]);
/// ```
pub fn for_others(notices: Vec<Notice>, actor: &str) -> Vec<Notice> {
    notices.into_iter().filter(|n| n.to != actor).collect()
}

/// Writes `notices` by `actor` in one transaction of their own and drops
/// the recipients' badges.
pub async fn send(st: &ProjectsState, actor: &str, notices: Vec<Notice>) {
    let notices = for_others(notices, actor);
    if notices.is_empty() {
        return;
    }
    let written = async {
        let mut tx = st.core.pool.begin().await?;
        let mut outbox = Outbox::new();
        for n in &notices {
            let note =
                Note { title: &n.title, description: &n.description, button: None, url: None, created_by: actor };
            outbox.personal(&mut tx, &[n.to.as_str()], &note).await?;
        }
        outbox.commit(tx, &st.core.django_cache).await
    };
    if let Err(e) = written.await {
        tracing::warn!(error = %e, "projects: could not write a notification");
    }
}
