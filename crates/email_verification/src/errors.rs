//! The refusals of email verification: a machine-readable `error_code`, a
//! line for people and an HTTP status, as the design's contract has them.
//!
//! Answered as `{"hasError": true, "statusCode": s, "message": {"general":
//! [text], "error_code": code}, "response": {...}}` with `retry_after` or
//! `attempts_left` in `response` when they apply.

use platform::envelope::{ApiError, Message};
use serde_json::{Map, Value, json};

/// Why a request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// Not an address an account can have.
    InvalidEmail,
    /// Another account has the address.
    EmailTaken,
    /// The new address is the current one.
    EmailUnchanged,
    /// A code was sent less than a minute ago.
    CodeCooldown,
    /// Too many codes or requests.
    CodeRateLimited,
    /// The code is wrong.
    InvalidCode,
    /// No live code: it expired, was used, or the address moved on.
    CodeExpired,
    /// The mail could not be queued.
    MailSendFailed,
    /// A signup without proof of its address.
    EmailVerificationRequired,
    /// A profile edit that changes the email.
    EmailChangeRequiresVerification,
    /// An email change without the current password.
    PasswordRequired,
    /// An email change with a wrong password.
    InvalidPassword,
    /// The caller's account is gone.
    UserNotFound,
    /// Deleting an account that has a password, without it.
    DeleteNeedsPassword,
    /// Deleting an account without a password, without a mailed code.
    DeleteNeedsCode,
    /// The code store did not answer in time (beyond spec A, whose Django
    /// answered 500).
    Unavailable,
}

impl Code {
    /// The `error_code` clients branch on.
    pub fn key(self) -> &'static str {
        match self {
            Self::InvalidEmail => "invalid_email",
            Self::EmailTaken => "email_taken",
            Self::EmailUnchanged => "email_unchanged",
            Self::CodeCooldown => "code_cooldown",
            Self::CodeRateLimited => "code_rate_limited",
            Self::InvalidCode => "invalid_code",
            Self::CodeExpired => "code_expired",
            Self::MailSendFailed => "mail_send_failed",
            Self::EmailVerificationRequired => "email_verification_required",
            Self::EmailChangeRequiresVerification => "email_change_requires_verification",
            Self::PasswordRequired | Self::DeleteNeedsPassword => "password_required",
            Self::InvalidPassword => "invalid_password",
            Self::UserNotFound => "user_not_found",
            Self::DeleteNeedsCode => "code_required",
            Self::Unavailable => "service_unavailable",
        }
    }

    /// The line shown to people.
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidEmail => "Enter a valid email address.",
            Self::EmailTaken => "An account with this email already exists. Sign in instead.",
            Self::EmailUnchanged => "That's already your email address.",
            Self::CodeCooldown => "Please wait before asking for another code.",
            Self::CodeRateLimited => "Too many requests. Please try again later.",
            Self::InvalidCode => "That code isn't right. Check the email and try again.",
            Self::CodeExpired => "This code has expired. Ask for a new one.",
            Self::MailSendFailed => "We couldn't send the email. Please try again.",
            Self::EmailVerificationRequired => "Please verify your email address to continue.",
            Self::EmailChangeRequiresVerification => "To change your email, use Account settings → Change email.",
            Self::PasswordRequired => "Enter your current password to change your email.",
            Self::InvalidPassword => "Your current password is incorrect.",
            Self::UserNotFound => "We couldn't find your account.",
            Self::DeleteNeedsPassword => "Enter your password to delete your account.",
            Self::DeleteNeedsCode => "Enter the code we emailed you to delete your account.",
            Self::Unavailable => "Something went wrong on our side. Please try again.",
        }
    }

    /// The HTTP status, also the body's `statusCode`.
    pub fn status(self) -> u16 {
        match self {
            Self::EmailTaken => 409,
            Self::CodeCooldown | Self::CodeRateLimited => 429,
            Self::MailSendFailed | Self::Unavailable => 503,
            Self::PasswordRequired | Self::InvalidPassword | Self::DeleteNeedsPassword | Self::DeleteNeedsCode => 403,
            Self::UserNotFound => 404,
            _ => 400,
        }
    }
}

/// A refusal with its details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    /// Why.
    pub code: Code,
    /// Seconds until a new code or request may be asked for.
    pub retry_after: Option<u64>,
    /// Guesses left on the code.
    pub attempts_left: Option<u64>,
}

impl From<Code> for Refusal {
    fn from(code: Code) -> Self {
        Self { code, retry_after: None, attempts_left: None }
    }
}

impl Refusal {
    /// `code` with the wait before the next try.
    pub fn wait(code: Code, retry_after: u64) -> Self {
        Self { retry_after: Some(retry_after), ..code.into() }
    }

    /// [`Code::InvalidCode`] with the guesses left.
    pub fn wrong_code(attempts_left: u64) -> Self {
        Self { attempts_left: Some(attempts_left), ..Code::InvalidCode.into() }
    }
}

impl From<Refusal> for ApiError {
    /// ```
    /// use axum::response::IntoResponse;
    /// use email_verification::errors::{Code, Refusal};
    /// use platform::envelope::ApiError;
    /// let ApiError::Failure { status, message, response } = ApiError::from(Refusal::wait(Code::CodeCooldown, 42)) else {
    ///     unreachable!()
    /// };
    /// assert_eq!(status, 429);
    /// assert_eq!(message.extra["error_code"], "code_cooldown");
    /// assert_eq!(*response, serde_json::json!({"retry_after": 42}));
    /// let plain = ApiError::from(Refusal::from(Code::EmailTaken)).into_response();
    /// assert_eq!(plain.status(), 409);
    /// ```
    fn from(r: Refusal) -> Self {
        let mut extra = Map::new();
        extra.insert("error_code".into(), json!(r.code.key()));
        let mut response = Map::new();
        if let Some(wait) = r.retry_after {
            response.insert("retry_after".into(), json!(wait));
        }
        if let Some(left) = r.attempts_left {
            response.insert("attempts_left".into(), json!(left));
        }
        ApiError::Failure {
            status: r.code.status(),
            message: Box::new(Message { general: vec![json!(r.code.message())], extra }),
            response: Box::new(Value::Object(response)),
        }
    }
}

impl From<Code> for ApiError {
    fn from(code: Code) -> Self {
        Refusal::from(code).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Code; 16] = [
        Code::InvalidEmail,
        Code::EmailTaken,
        Code::EmailUnchanged,
        Code::CodeCooldown,
        Code::CodeRateLimited,
        Code::InvalidCode,
        Code::CodeExpired,
        Code::MailSendFailed,
        Code::EmailVerificationRequired,
        Code::EmailChangeRequiresVerification,
        Code::PasswordRequired,
        Code::InvalidPassword,
        Code::UserNotFound,
        Code::DeleteNeedsPassword,
        Code::DeleteNeedsCode,
        Code::Unavailable,
    ];

    #[test]
    fn each_code_has_the_contracts_status() {
        let statuses: Vec<(&str, u16)> = ALL.iter().map(|c| (c.key(), c.status())).collect();
        assert_eq!(
            statuses,
            [
                ("invalid_email", 400),
                ("email_taken", 409),
                ("email_unchanged", 400),
                ("code_cooldown", 429),
                ("code_rate_limited", 429),
                ("invalid_code", 400),
                ("code_expired", 400),
                ("mail_send_failed", 503),
                ("email_verification_required", 400),
                ("email_change_requires_verification", 400),
                ("password_required", 403),
                ("invalid_password", 403),
                ("user_not_found", 404),
                ("password_required", 403),
                ("code_required", 403),
                ("service_unavailable", 503),
            ]
        );
        assert!(ALL.iter().all(|c| c.message().ends_with('.')));
    }

    #[test]
    fn a_wrong_code_says_how_many_guesses_are_left() {
        let ApiError::Failure { status, message, response } = ApiError::from(Refusal::wrong_code(3)) else {
            panic!("a failure")
        };
        assert_eq!(status, 400);
        assert_eq!(message.general, [json!("That code isn't right. Check the email and try again.")]);
        assert_eq!(*response, json!({"attempts_left": 3}));
        let ApiError::Failure { response, .. } = ApiError::from(Code::CodeExpired) else { panic!("a failure") };
        assert_eq!(*response, json!({}));
    }
}
