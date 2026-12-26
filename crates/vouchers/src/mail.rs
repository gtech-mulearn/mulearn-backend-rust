//! The voucher mail: a job for the wave 5 Rust worker, queued after the
//! commit, never sent in the request (W5-KV-4).
//!
//! Django drew the voucher card (PIL) and sent it by SMTP inside the
//! request, once per voucher. No `mu_celery` task can carry that mail:
//! `send_email` renders a template file and its JSON message cannot hold an
//! attachment. So the job [`TASK`] goes on the Rust worker's own list
//! (`platform::celery::RUST_QUEUE`), one message per voucher, its arguments
//! `[voucher_id, kind]` ([`Kind`]). The worker reads the voucher, its holder
//! and task when it runs, skips a voucher deleted or claimed since, draws
//! the card ("July" alone when the week is empty, W5-KV-13) and mails the
//! holder Django's text for `kind`, subject "Congratulations on earning
//! Karma points!".
//!
//! W5-KV-17: an edit that changes the holder, task, karma, month or week
//! queues the mail again ([`changed`]), so the current holder has the
//! current card.

use platform::celery::Task;
use serde_json::json;

/// The job's name.
pub const TASK: &str = "mulearn_rs.vouchers.send_voucher_mail";

/// Which of Django's texts the mail uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Made by the create route ("Greetings from GTech µLearn!").
    Create,
    /// Made by the import ("Greetings from GTech MuLearn!").
    Import,
    /// Changed by an edit (the create text).
    Update,
}

impl Kind {
    /// The job argument.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Import => "import",
            Self::Update => "update",
        }
    }
}

/// The job for voucher `id`.
///
/// ```
/// use vouchers::mail::{Kind, job};
/// let task = job("v-1", Kind::Import);
/// assert_eq!((task.name, task.queue), (vouchers::mail::TASK, platform::celery::RUST_QUEUE));
/// assert_eq!(task.args, [serde_json::json!("v-1"), serde_json::json!("import")]);
/// ```
#[must_use]
pub fn job(id: &str, kind: Kind) -> Task {
    Task::new(TASK, vec![json!(id), json!(kind.as_str())]).for_rust_worker()
}

/// What the mail shows of a voucher: holder, task, karma, month, week.
pub type Shown<'a> = (&'a str, &'a str, i32, &'a str, Option<&'a str>);

/// Whether an edit changed anything the mail shows.
///
/// ```
/// let before = ("u1", "t1", 5, "May", Some("W1"));
/// assert!(!vouchers::mail::changed(before, before));
/// assert!(vouchers::mail::changed(before, ("u1", "t1", 6, "May", Some("W1"))));
/// assert!(vouchers::mail::changed(before, ("u1", "t1", 5, "May", None)));
/// ```
#[must_use]
pub fn changed(before: Shown<'_>, after: Shown<'_>) -> bool {
    before != after
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_names_its_text() {
        let kinds: Vec<&str> = [Kind::Create, Kind::Import, Kind::Update].iter().map(|k| k.as_str()).collect();
        assert_eq!(kinds, ["create", "import", "update"]);
        assert!(!job("v", Kind::Create).hide_args, "ids only: nothing to hide");
    }
}
