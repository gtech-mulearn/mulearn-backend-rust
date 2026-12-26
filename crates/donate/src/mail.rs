//! The receipt mail: a job for the wave 5 Rust worker, queued after the
//! commit of a donation's first verify, never sent in the request
//! (W5-DON-4) and never for a replay (W5-DON-1).
//!
//! Django mailed `mails/donation_confirmation.html` by SMTP inside the
//! request, the receipt attached. No `mu_celery` task can carry it: the
//! JSON message of `send_email` cannot hold an attachment. So the job
//! [`TASK`] goes on the Rust worker's own list
//! (`platform::celery::RUST_QUEUE`), its arguments `[donation_id, kind,
//! email, invoice_number, invoice_pdf]` ([`Kind`]; the PDF in base64) and
//! hidden from display copies. The worker mails `email` the template with
//! the subject of `kind` and the PDF as "Mulearn_Donation_Receipt.pdf".

use platform::celery::Task;
use serde_json::json;

/// The worker job's name.
pub const TASK: &str = "mulearn_rs.donate.send_receipt_mail";

/// Which subject the mail takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// "Thank You for Your Donation to µLearn!"
    OneTime,
    /// "Thank You for Your Recurring Donation to µLearn!"
    Recurring,
}

impl Kind {
    /// The job's `kind` argument.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OneTime => "one-time",
            Self::Recurring => "recurring",
        }
    }

    /// Django's subject.
    #[must_use]
    pub fn subject(self) -> &'static str {
        match self {
            Self::OneTime => "Thank You for Your Donation to µLearn!",
            Self::Recurring => "Thank You for Your Recurring Donation to µLearn!",
        }
    }
}

/// The job for donation `id`.
///
/// ```
/// use donate::mail::{Kind, job};
/// let t = job("d1", Kind::Recurring, "a@b.org", "MUL1", "JVBERi0=");
/// assert_eq!(t.args, [serde_json::json!("d1"), "recurring".into(), "a@b.org".into(), "MUL1".into(), "JVBERi0=".into()]);
/// assert_eq!(t.queue, platform::celery::RUST_QUEUE);
/// ```
#[must_use]
pub fn job(id: &str, kind: Kind, email: &str, invoice_number: &str, invoice_pdf: &str) -> Task {
    Task::new(TASK, vec![json!(id), json!(kind.as_str()), json!(email), json!(invoice_number), json!(invoice_pdf)])
        .hidden()
        .for_rust_worker()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_has_django_s_subject() {
        assert_eq!(Kind::OneTime.as_str(), "one-time");
        assert!(Kind::Recurring.subject().contains("Recurring"));
        assert!(!Kind::OneTime.subject().contains("Recurring"));
    }
}
