//! Email verification (wave 2): codes that prove an inbox before an
//! account exists, for a signed-in account, and for an email change.
//!
//! The contract is that of the email verification design the dashboard's
//! screens were built for: a six-digit code, mailed and kept only as an
//! HMAC, proves an address; a signup proves its address before the account
//! is created (`register/` takes the token [`signup::verify`] answers); a
//! changed address never inherits the old one's proof ([`proof`]).
//! Refusals carry an `error_code` ([`errors`]).
//!
//! | Route (`/api/v1/…`) | Method | Access | Module |
//! |---|---|---|---|
//! | `register/email-code/`, `register/email-code/verify/` | POST | anyone | [`signup`] |
//! | `email-verification/status/` | GET | login | [`account`] |
//! | `email-verification/verify/request/`, `…/verify/confirm/` | POST | login | [`account`] |
//! | `email-verification/change/request/`, `…/change/confirm/` | POST | login | [`change`] |
#![forbid(unsafe_code)]

pub mod account;
pub mod address;
pub mod change;
pub mod codes;
pub mod errors;
pub mod proof;
pub mod signup;
pub mod token;

use axum::Router;
use axum::routing::{get, post};
use codes::{Codes, Purpose, Sent};
use errors::{Code, Refusal};
use platform::Core;
use platform::throttle::{Limiter, Rate};
use serde_json::{Value, json};
use sqlx::MySqlPool;

/// Code sends per client address (`EMAIL_CODE_IP_RATE`'s default).
pub const SENDS_PER_IP: Rate = Rate::per_hour(60);

/// Code checks per client address: five times the sends.
pub const CHECKS_PER_IP: Rate = Rate::per_hour(300);

/// Account requests per user.
pub const PER_USER: Rate = Rate::per_hour(30);

/// State of the verification routes.
#[derive(Clone)]
pub struct EmailState {
    /// Shared dependencies.
    pub core: Core,
    /// Signup code sends per client address.
    pub sends: Limiter,
    /// Signup code checks per client address.
    pub checks: Limiter,
    /// Account requests per user.
    pub users: Limiter,
}

platform::auth_from_core!(EmailState);

impl EmailState {
    /// Fresh state.
    pub fn new(core: Core) -> Self {
        let factor = core.settings.throttle_factor;
        Self {
            sends: Limiter::new("email_code_ip", SENDS_PER_IP.times(factor)),
            checks: Limiter::new("email_code_verify_ip", CHECKS_PER_IP.times(factor)),
            users: Limiter::new("email_verification_user", PER_USER.times(factor)),
            core,
        }
    }

    /// The code store.
    pub fn codes(&self) -> Codes<'_> {
        Codes::new(&self.core.django_cache, &self.core.settings.secret_key)
    }
}

/// Counts a request for `key` on `limiter`, or refuses it with the wait.
///
/// # Errors
/// [`Code::CodeRateLimited`] with the wait.
pub fn limit(limiter: &Limiter, key: &str) -> Result<(), Refusal> {
    limiter.take(key).map_err(|wait| Refusal::wait(Code::CodeRateLimited, wait))
}

/// Unix seconds now.
fn now() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp()).unwrap_or_default()
}

/// Whether an account other than `except` has `email`. Every account
/// counts, suspended ones too: they still hold their address.
async fn in_use(pool: &MySqlPool, email: &str, except: Option<&str>) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM `user` WHERE email = ? AND id <> COALESCE(?, ''))")
        .bind(email)
        .bind(except)
        .fetch_one(pool)
        .await
}

/// Mails a fresh code for `subject` to `email` and answers `{expires_in,
/// resend_after, sent_to}`: charged first, given back when the mail cannot
/// be queued.
///
/// # Errors
/// The code store's refusals, or [`Code::MailSendFailed`].
pub async fn send_code(core: &Core, purpose: Purpose, subject: &str, email: &str) -> Result<Value, Refusal> {
    let (codes, at) = (Codes::new(&core.django_cache, &core.settings.secret_key), now());
    let (code, Sent { expires_in, resend_after }) = codes.issue(purpose, subject, email, at).await?;
    let to = address::mask(email);
    if let Err(err) = core.celery.send(&proof::code_mail(purpose, email, &code)).await {
        tracing::warn!(error = %err, purpose = purpose.as_str(), %to, "verification code not queued");
        codes.refund(purpose, subject, email, at).await;
        return Err(Code::MailSendFailed.into());
    }
    tracing::info!(purpose = purpose.as_str(), %to, "verification code sent");
    Ok(json!({"expires_in": expires_in, "resend_after": resend_after, "sent_to": to}))
}

/// Every verification route.
pub fn router(state: EmailState) -> Router {
    let v = "/api/v1/email-verification";
    Router::new()
        .route("/api/v1/register/email-code/", post(signup::send))
        .route("/api/v1/register/email-code/verify/", post(signup::verify))
        .route(&format!("{v}/status/"), get(account::status))
        .route(&format!("{v}/verify/request/"), post(account::request))
        .route(&format!("{v}/verify/confirm/"), post(account::confirm))
        .route(&format!("{v}/change/request/"), post(change::request))
        .route(&format!("{v}/change/confirm/"), post(change::confirm))
        .with_state(state)
}
