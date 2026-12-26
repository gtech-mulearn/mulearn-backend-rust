//! Django's mail templates (`api/templates/mails/`), embedded in the worker
//! at build time, and the allow-list of the ones a `send_email` message may
//! name (W5-CEL-2, -16).
//!
//! The copies under `crates/worker/templates/mails/` are byte for byte
//! Django's (dev a36b53e6), plus `email_verification/code.html` and
//! `email_changed.html` from `feat/futuremug-sso` with the account-deletion
//! wording Rust's self-erasure needs (the same files as
//! `worker_templates/mails/`, which the Python worker reads until the task
//! moves). Only templates a producer names are copied; the launchpad and
//! circle-invitation mails have no Rust producer.

use serde_json::{Map, Value, json};

use super::render::{RenderError, render as render_named};

/// Every embedded template, by its name under Django's template folder.
const FILES: [(&str, &str); 12] = [
    ("mails/base_mail.html", include_str!("../../../templates/mails/base_mail.html")),
    ("mails/donation_confirmation.html", include_str!("../../../templates/mails/donation_confirmation.html")),
    ("mails/forgot_password.html", include_str!("../../../templates/mails/forgot_password.html")),
    ("mails/mentor_verification.html", include_str!("../../../templates/mails/mentor_verification.html")),
    ("mails/mucoin.html", include_str!("../../../templates/mails/mucoin.html")),
    ("mails/user_referral.html", include_str!("../../../templates/mails/user_referral.html")),
    ("mails/user_registration.html", include_str!("../../../templates/mails/user_registration.html")),
    ("mails/KKEM/base_kkem.html", include_str!("../../../templates/mails/KKEM/base_kkem.html")),
    (
        "mails/KKEM/integration_successful.html",
        include_str!("../../../templates/mails/KKEM/integration_successful.html"),
    ),
    ("mails/KKEM/verify_integration.html", include_str!("../../../templates/mails/KKEM/verify_integration.html")),
    ("mails/email_verification/code.html", include_str!("../../../templates/mails/email_verification/code.html")),
    (
        "mails/email_verification/email_changed.html",
        include_str!("../../../templates/mails/email_verification/email_changed.html"),
    ),
];

/// The templates a `send_email` message may name (the joined `address`),
/// each one a Rust or Django producer sends: signup, referral and μCoin
/// invitations, password reset, role verification, the two KKEM mails and
/// the two email-verification mails. The bases are only extended, and the
/// donation receipt is the receipt job's own.
pub const SEND_EMAIL: [&str; 9] = [
    "user_registration.html",
    "user_referral.html",
    "mucoin.html",
    "forgot_password.html",
    "mentor_verification.html",
    "KKEM/integration_successful.html",
    "KKEM/verify_integration.html",
    "email_verification/code.html",
    "email_verification/email_changed.html",
];

/// The receipt job's template.
pub const RECEIPT: &str = "donation_confirmation.html";

/// The embedded template `name` (`mails/...`).
pub fn lookup(name: &str) -> Option<&'static str> {
    FILES.iter().find(|(n, _)| *n == name).map(|(_, text)| *text)
}

/// Renders `mails/<name>` with Django's mail context, `{"user": user,
/// "base_url": base_url}` (`send_template_mail`; `base_url` is
/// `FR_DOMAIN_NAME`).
///
/// # Errors
/// No such template, or one that does not render.
pub fn render(name: &str, user: &Map<String, Value>, base_url: &str) -> Result<String, RenderError> {
    let context = json!({"user": user, "base_url": base_url});
    let Value::Object(context) = context else { unreachable!("json! of an object") };
    render_named(&lookup, &format!("mails/{name}"), &context)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> Map<String, Value> {
        let v = json!({"email": "asha@example.org", "full_name": "asha <b>menon</b>", "muid": "asha@mulearn",
                       "token": "t-1", "code": "123456", "purpose": "delete", "minutes": 10, "role": "Mentor",
                       "role_title": "mentor", "new_email_masked": "a***@x.org", "changed_at": "1 Jan",
                       "inviter_name": "Ravi", "invite_code": "INV1", "reset_link": "https://x/r",
                       "expires_in": "1 hour", "link_id": "l-1", "verified": false});
        v.as_object().unwrap().clone()
    }

    #[test]
    fn every_allowed_template_and_the_receipt_render() {
        for name in SEND_EMAIL.iter().chain([&RECEIPT]) {
            let html = render(name, &user(), "https://app.example").unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(html.contains("<html") || html.contains("<!DOCTYPE"), "{name} renders inside its base");
            assert!(!html.contains("{%") && !html.contains("{{"), "{name} leaves no tag");
            assert!(!html.contains("<b>menon</b>"), "{name} escapes the context");
        }
        let code = render("email_verification/code.html", &user(), "").unwrap();
        assert!(code.contains("Confirm deleting your account") && code.contains("123456"));
        let reset = render("forgot_password.html", &user(), "https://app.example").unwrap();
        assert!(reset.contains("https://app.example"), "base_url is FR_DOMAIN_NAME");
    }

    #[test]
    fn every_file_is_reachable_and_unknown_names_are_not() {
        for (name, _) in FILES {
            assert!(lookup(name).is_some());
        }
        assert!(lookup("mails/launchpad-REG.html").is_none());
        assert!(matches!(render("../settings.py", &user(), ""), Err(RenderError::Missing(_))));
        for name in SEND_EMAIL {
            assert!(lookup(&format!("mails/{name}")).is_some(), "{name}");
        }
    }

    #[test]
    fn the_python_worker_s_copies_are_the_same_files() {
        let code = include_str!("../../../../../worker_templates/mails/email_verification/code.html");
        let changed = include_str!("../../../../../worker_templates/mails/email_verification/email_changed.html");
        assert_eq!(lookup("mails/email_verification/code.html"), Some(code));
        assert_eq!(lookup("mails/email_verification/email_changed.html"), Some(changed));
    }
}
