//! What `user` says about the current address: `email_verified_at` (when
//! it was last proven, NULL when not) and `email_verified_via` (how).
//!
//! A changed address never inherits the old one's proof. Every route that
//! changes an email calls [`on_change`] in the transaction of the change
//! and [`after_change`] once it has committed: reset links and login OTPs
//! were mailed to the old inbox, so they go, and so do codes still
//! waiting; a proven old inbox is told.

use chrono::{FixedOffset, Utc};
use platform::Core;
use platform::celery::Task;
use serde_json::json;
use sqlx::MySqlConnection;

use crate::address;
use crate::codes::{Codes, Purpose};

/// How an address was proven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// A code at signup.
    Signup,
    /// A code for the signed-in account.
    Account,
    /// A code sent to the new address of an email change.
    EmailChange,
    /// Google's own check, at a Google signup.
    Google,
    /// A password reset link, mailed to the current address.
    PasswordReset,
}

impl Via {
    /// The column's value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Signup => "signup",
            Self::Account => "account",
            Self::EmailChange => "email_change",
            Self::Google => "google",
            Self::PasswordReset => "password_reset",
        }
    }
}

/// Whether `new` is another inbox than `old`.
///
/// ```
/// use email_verification::proof::is_change;
/// assert!(!is_change("Asha@Example.com", " asha@example.com"));
/// assert!(is_change("asha@example.com", "asha2@example.com"));
/// ```
pub fn is_change(old: &str, new: &str) -> bool {
    address::normalize(old) != address::normalize(new)
}

/// Whether a body's `email` asks to move `current` to another inbox: sent,
/// not null, and another address once normalised. Anything but text
/// normalises to `""`, so it asks for a change too.
///
/// ```
/// use email_verification::proof::asks_change;
/// use serde_json::json;
/// assert!(!asks_change("asha@example.com", None));
/// assert!(!asks_change("asha@example.com", Some(&json!(null))));
/// assert!(!asks_change("asha@example.com", Some(&json!(" Asha@Example.com"))));
/// assert!(asks_change("asha@example.com", Some(&json!("asha2@example.com"))));
/// assert!(asks_change("asha@example.com", Some(&json!(5))));
/// ```
pub fn asks_change(current: &str, sent: Option<&serde_json::Value>) -> bool {
    match sent {
        None | Some(serde_json::Value::Null) => false,
        Some(value) => is_change(current, &address::normalize_value(Some(value))),
    }
}

/// Records `via` for `user_id` when nothing is recorded yet and `email` is
/// still the user's address; whether it did. The addresses are compared as
/// bytes: the column's collation folds accents as well as case, which would
/// credit proof of one address to a look-alike. MySQL's lowercasing may
/// differ from Rust's on rare letters, which can only refuse a proof.
///
/// # Errors
/// The database's.
pub async fn mark_if_current(conn: &mut MySqlConnection, user_id: &str, email: &str, via: Via) -> sqlx::Result<bool> {
    let email = address::normalize(email);
    if email.is_empty() {
        return Ok(false);
    }
    let done = sqlx::query(
        "UPDATE `user` SET email_verified_at = UTC_TIMESTAMP(), email_verified_via = ?
         WHERE id = ? AND email_verified_at IS NULL
           AND CAST(LOWER(TRIM(email)) AS BINARY) = CAST(? AS BINARY)",
    )
    .bind(via.as_str())
    .bind(user_id)
    .bind(&email)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Records `via` for `user_id`'s current address when nothing is recorded
/// yet: for proof that reached whatever the address is now, such as a
/// password reset link (an email change revokes the links mailed before it).
///
/// # Errors
/// The database's.
pub async fn mark_current(conn: &mut MySqlConnection, user_id: &str, via: Via) -> sqlx::Result<bool> {
    let done = sqlx::query(
        "UPDATE `user` SET email_verified_at = UTC_TIMESTAMP(), email_verified_via = ? WHERE id = ? AND email_verified_at IS NULL",
    )
    .bind(via.as_str())
    .bind(user_id)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Whether `user_id`'s current address is proven, and when.
///
/// # Errors
/// The database's.
pub async fn verified_at(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<chrono::NaiveDateTime>> {
    let row: Option<Option<chrono::NaiveDateTime>> =
        sqlx::query_scalar("SELECT email_verified_at FROM `user` WHERE id = ?")
            .bind(user_id)
            .fetch_optional(conn)
            .await?;
    Ok(row.flatten())
}

/// In the transaction that changes `user_id`'s email: the new address is
/// proven by `proven` or not at all, and the reset links and login OTPs
/// mailed to the old one are revoked.
///
/// # Errors
/// The database's.
pub async fn on_change(conn: &mut MySqlConnection, user_id: &str, proven: Option<Via>) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE `user` SET email_verified_at = IF(? IS NULL, NULL, UTC_TIMESTAMP()), email_verified_via = ? WHERE id = ?",
    )
    .bind(proven.map(Via::as_str))
    .bind(proven.map(Via::as_str))
    .bind(user_id)
    .execute(&mut *conn)
    .await?;
    forget_access(conn, user_id).await
}

/// Deletes `user_id`'s pending reset links and login OTPs, in the caller's
/// transaction: they were mailed to an address the account no longer
/// answers to, or the account is being erased.
///
/// # Errors
/// The database's.
pub async fn forget_access(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM forgot_password WHERE user_id = ?").bind(user_id).execute(&mut *conn).await?;
    sqlx::query("DELETE FROM otp_verification WHERE user_id = ?").bind(user_id).execute(&mut *conn).await?;
    Ok(())
}

/// The old address of a change, read before it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Old {
    /// The address.
    pub email: String,
    /// Whether it was proven.
    pub verified: bool,
}

/// `user_id`'s address and whether it is proven, read in the change's
/// transaction before the update.
///
/// # Errors
/// The database's.
pub async fn old(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<Old>> {
    let row: Option<(String, Option<chrono::NaiveDateTime>)> =
        sqlx::query_as("SELECT email, email_verified_at FROM `user` WHERE id = ?")
            .bind(user_id)
            .fetch_optional(conn)
            .await?;
    Ok(row.map(|(email, at)| Old { email, verified: at.is_some() }))
}

/// After the change has committed: codes still waiting for `user_id` go,
/// and a proven old inbox is told the address moved to `new_email`.
pub async fn after_change(core: &Core, user_id: &str, old: &Old, new_email: &str) {
    Codes::new(&core.django_cache, &core.settings.secret_key).revoke(user_id).await;
    if old.verified {
        core.celery.hand_off(changed_mail(&old.email, new_email, Utc::now()), "email_changed_mail");
    }
}

/// The notice to the old inbox (`send_email(context, subject, templates)`).
///
/// ```
/// use chrono::TimeZone;
/// let at = chrono::Utc.with_ymd_and_hms(2026, 12, 24, 6, 30, 0).unwrap();
/// let task = email_verification::proof::changed_mail("old@x.org", "New@Example.com", at);
/// assert_eq!(task.name, "mu_celery.task.send_email");
/// assert_eq!(
///     task.args[0],
///     serde_json::json!({"email": "old@x.org", "new_email_masked": "n•••@example.com", "changed_at": "24 Dec 2026, 12:00 PM IST"})
/// );
/// ```
pub fn changed_mail(old_email: &str, new_email: &str, at: chrono::DateTime<Utc>) -> Task {
    let ist = FixedOffset::east_opt(5 * 3600 + 1800).expect("a valid offset");
    let changed_at = at.with_timezone(&ist).format("%d %b %Y, %I:%M %p IST").to_string();
    Task::new(
        "mu_celery.task.send_email",
        vec![
            json!({"email": old_email, "new_email_masked": address::mask(new_email), "changed_at": changed_at}),
            json!("Your µLearn email was changed"),
            json!(["email_verification", "email_changed.html"]),
        ],
    )
    .hidden()
}

/// The mail that carries a code.
///
/// ```
/// use email_verification::codes::Purpose;
/// let task = email_verification::proof::code_mail(Purpose::Account, "a@b.org", "123456");
/// assert_eq!(task.args[0], serde_json::json!({"email": "a@b.org", "code": "123456", "purpose": "account", "minutes": 10}));
/// assert_eq!(task.args[1], "Your µLearn verification code");
/// assert_eq!(task.args[2], serde_json::json!(["email_verification", "code.html"]));
/// let task = email_verification::proof::code_mail(Purpose::Delete, "a@b.org", "123456");
/// assert_eq!(task.args[0]["purpose"], "delete");
/// assert_eq!(task.args[1], "Your µLearn account deletion code");
/// ```
pub fn code_mail(purpose: Purpose, email: &str, code: &str) -> Task {
    Task::new(
        "mu_celery.task.send_email",
        vec![
            json!({"email": email, "code": code, "purpose": purpose.as_str(), "minutes": crate::codes::TTL / 60}),
            json!(purpose.mail_subject()),
            json!(["email_verification", "code.html"]),
        ],
    )
    .hidden()
}
