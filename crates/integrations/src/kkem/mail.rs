//! The two KKEM mails, as Django's `send_email(context, subject, templates)`
//! task, queued after the commit (W5-KKM-21). Both carry an address, so
//! both are queued hidden.
//!
//! The request mail's token is a [`platform::signed`] token bound to its
//! purpose and to the link, never a session or login token (W5-KKM-2).

use platform::celery::Task;
use platform::config::Secret;
use platform::signed;
use serde_json::json;

/// The task Django's workers run.
pub const TASK: &str = "mu_celery.task.send_email";
/// Subject of the mail after a link is made.
pub const LINKED_SUBJECT: &str = "Integration Successfully Completed!";
/// Subject of the mail after a link is requested.
pub const REQUEST_SUBJECT: &str = "KKEM integration request!";
/// The purpose the request token is sealed for.
pub const PURPOSE: &str = "kkem-link-confirm";
/// How long a request token lives, in seconds (Django's one hour).
pub const LIFETIME_SECS: i64 = 3600;

/// The account a mail goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    /// Address.
    pub email: String,
    /// Name shown in the mail.
    pub full_name: String,
    /// μID shown in the mail.
    pub muid: String,
}

/// "Integration Successfully Completed!" (`KKEM/integration_successful.html`).
///
/// ```
/// use integrations::kkem::mail::{Recipient, linked};
/// let to = Recipient { email: "a@x.org".into(), full_name: "Asha".into(), muid: "asha@mulearn".into() };
/// let task = linked(&to);
/// assert_eq!(task.name, "mu_celery.task.send_email");
/// assert_eq!(task.args[0]["muid"], "asha@mulearn");
/// assert_eq!(task.args[2], serde_json::json!(["KKEM", "integration_successful.html"]));
/// ```
pub fn linked(to: &Recipient) -> Task {
    let context = json!({"email": to.email, "full_name": to.full_name, "muid": to.muid});
    Task::new(TASK, vec![context, json!(LINKED_SUBJECT), json!(["KKEM", "integration_successful.html"])]).hidden()
}

/// "KKEM integration request!" (`KKEM/verify_integration.html`), with the
/// serializer's view of the link and the confirmation token.
pub fn request(to: &Recipient, link_id: &str, token: &str) -> Task {
    let context = json!({
        "email": to.email, "full_name": to.full_name, "muid": to.muid,
        "link_id": link_id, "verified": false, "token": token,
    });
    Task::new(TASK, vec![context, json!(REQUEST_SUBJECT), json!(["KKEM", "verify_integration.html"])]).hidden()
}

/// The confirmation token of the link `link_id`: the link id, then a seal
/// over it for [`PURPOSE`] that expires [`LIFETIME_SECS`] after `now`.
///
/// ```
/// use integrations::kkem::mail::{confirmed_link, token};
/// use platform::config::Secret;
/// let key = Secret::new("k");
/// let t = token(&key, "link-1", 1_000);
/// assert_eq!(confirmed_link(&key, &t, 4_600).as_deref(), Some("link-1"));
/// assert_eq!(confirmed_link(&key, &t, 4_601), None, "expired");
/// assert_eq!(confirmed_link(&Secret::new("other"), &t, 1_000), None);
/// assert_eq!(confirmed_link(&key, &t.replacen("link-1", "link-2", 1), 1_000), None, "bound to the link");
/// ```
pub fn token(secret: &Secret, link_id: &str, now: i64) -> String {
    format!("{link_id}.{}", signed::seal(secret, PURPOSE, link_id, now + LIFETIME_SECS))
}

/// The link a confirmation token names, while it is valid at `now`.
pub fn confirmed_link(secret: &Secret, token: &str, now: i64) -> Option<String> {
    let (link_id, sealed) = token.split_once('.')?;
    signed::check(secret, PURPOSE, link_id, sealed, now).then(|| link_id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_sealed_for_the_confirm_purpose() {
        let key = Secret::new("k");
        assert_eq!(confirmed_link(&key, &token(&key, "link-1", 1_000), 1_000).as_deref(), Some("link-1"));
        let elsewhere = format!("link-1.{}", signed::seal(&key, "login", "link-1", 5_000));
        assert_eq!(confirmed_link(&key, &elsewhere, 1_000), None, "another purpose's seal");
        assert_eq!(confirmed_link(&key, "link-1", 1_000), None, "no seal");
    }
}
