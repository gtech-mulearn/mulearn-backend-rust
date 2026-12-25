//! Job applications (Django `JobApplicationAPI`, `ApplicationStatusAPI`,
//! `UserApplication*API`, `UserAppliedJobsAPI`, job_views.py:483-705).
//!
//! - [`apply`]: POST `jobs/{job_id}/apply/` and its second mount POST
//!   `jobs/{job_id}/applications/` (owner ruling Q10).
//! - [`manage`]: the company's applicant list (GET on both mounts) and
//!   status decisions.
//! - [`mine`]: the applicant's own list, withdrawal and resubmission.
//!
//! "The job is open" is [`platform::jobs::LISTED`] for applying and
//! resubmitting (W4-COM-8: Django skipped the expiry on apply and checked no
//! job on resubmit).

pub mod apply;
pub mod manage;
pub mod mine;

use chrono::NaiveDateTime;
use platform::form::{Body, CharSpec, Errors, char_field};
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::form::checks;

/// A job that is not open (body code 404).
pub const NO_OPEN_JOB: &str = "Active job not found.";

/// An application with its applicant, as the company sees it
/// (`ApplicationTrackingSerializer`).
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct Tracked {
    pub id: String,
    pub job_id: String,
    pub applicant_name: Option<String>,
    pub applicant_email: Option<String>,
    pub resume_link: Option<String>,
    pub cover_letter: Option<String>,
    pub status: String,
    pub rejection_reason: Option<String>,
    pub applied_at: NaiveDateTime,
}

/// The columns of a [`Tracked`] (`a` the application, `u` the applicant).
pub const TRACKED: &str = "SELECT a.id, a.job_id, u.full_name AS applicant_name, u.email AS applicant_email,
    a.resume_link, a.cover_letter, CAST(a.status AS CHAR) AS status, a.rejection_reason, a.applied_at
    FROM user_job_application a JOIN `user` u ON u.id = a.user_id";

impl Tracked {
    /// `ApplicationTrackingSerializer`.
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "job": self.job_id,
            "applicant_name": self.applicant_name,
            "applicant_email": self.applicant_email,
            "resume_link": self.resume_link,
            "cover_letter": self.cover_letter,
            "status": self.status,
            "rejection_reason": self.rejection_reason,
            "applied_at": drf_datetime(self.applied_at),
        })
    }
}

/// A `resume_link` value: text that is an http(s) link of at most 2048
/// bytes (W4-COM-28); blank or null only when `optional`.
///
/// # Errors
/// DRF's message.
pub fn resume(v: &Value, optional: bool) -> Result<Option<String>, String> {
    let spec = CharSpec { max_length: None, allow_null: optional, allow_blank: optional, trim: true };
    match char_field(v, &spec)? {
        Some(link) if !link.is_empty() => checks::url(&link).map(|()| Some(link)),
        other => Ok(other),
    }
}

/// `cover_letter`: optional text.
///
/// # Errors
/// DRF's message.
pub fn cover(v: &Value) -> Result<Option<String>, String> {
    char_field(v, &CharSpec { max_length: None, ..CharSpec::optional(0) })
}

/// A sent text field: `None` when absent, `Some(None)` for null.
pub type Sent = Option<Option<String>>;

/// The sent `resume_link` and `cover_letter` of `body`, each `None` when
/// absent; `required` asks for a resume link (with Django's message).
///
/// # Errors
/// The field errors.
pub fn links(body: &Body, required: bool) -> Result<(Sent, Sent), Errors> {
    let mut e = Errors::default();
    let resume_link = match body.get("resume_link") {
        None if required => {
            e.add("resume_link", "A resume link is required to apply for this job.");
            None
        }
        None => None,
        Some(v) => resume(v, !required).map_err(|m| e.add("resume_link", m)).ok(),
    };
    let cover_letter = body.get("cover_letter").and_then(|v| cover(v).map_err(|m| e.add("cover_letter", m)).ok());
    if e.is_empty() { Ok((resume_link, cover_letter)) } else { Err(e) }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_body as body;

    #[test]
    fn resume_links_must_be_web_links() {
        assert_eq!(resume(&json!(" https://cv.io/a "), false), Ok(Some("https://cv.io/a".into())));
        assert_eq!(resume(&json!("javascript:alert(1)"), false), Err(platform::form::INVALID_URL.into()));
        assert_eq!(resume(&json!(""), false), Err(platform::form::BLANK.into()));
        assert_eq!(resume(&json!(null), true), Ok(None));
        let e = links(&body(json!({})), true).unwrap_err();
        assert_eq!(e.0["resume_link"], json!(["A resume link is required to apply for this job."]));
        let (r, c) = links(&body(json!({"cover_letter": "Hi"})), false).unwrap();
        assert_eq!((r, c), (None, Some(Some("Hi".into()))));
    }
}
