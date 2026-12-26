//! Donations (`api/donate/`): the marketing site's five public routes for
//! Razorpay donations and bank transfer pledges. Donors do not log in.
//!
//! | Route (`donate/…`) | Method | Django view |
//! |---|---|---|
//! | `order/` | POST | `RazorPayOrderAPI` |
//! | `verify/` | POST | `RazorPayVerification` |
//! | `subscription/create/` | POST | `RazorPaySubscriptionAPI` |
//! | `subscription/verify/` | POST | `RazorPaySubscriptionVerification` |
//! | `bank-transfer/` | POST | `BankTransferAPI` |
//!
//! - Razorpay is called through `core.http` at the configured origin
//!   ([`razorpay`]); signatures are checked in constant time.
//! - A verify records one donation per payment id; a replay answers the
//!   stored donation's receipt and writes and mails nothing (W5-DON-1);
//!   [`store`], [`verify`].
//! - An existing donor's non-empty fields are never overwritten (W5-DON-2);
//!   [`donor`].
//! - Each route has a per-client-address limit (W5-DON-3); [`Limits`].
//! - The receipt is a PDF drawn here ([`receipt`]); its mail is a job for
//!   the wave 5 worker, queued after the commit (W5-DON-4); [`mail`].

#![forbid(unsafe_code)]

pub mod amount;
pub mod bank;
pub mod create;
pub mod donor;
pub mod form;
pub mod mail;
pub mod razorpay;
pub mod receipt;
pub mod store;
pub mod verify;

use axum::Router;
use axum::routing::post;
use platform::Core;
use platform::throttle::{Limiter, Rate};

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/donate";

/// The routes' per-client limits (W5-DON-3), each times
/// `Settings::throttle_factor`.
#[derive(Clone, Debug)]
pub struct Limits {
    /// `order/`: 10 a minute.
    pub order: Limiter,
    /// `verify/`: 30 a minute.
    pub verify: Limiter,
    /// `subscription/create/`: 10 a minute.
    pub subscription: Limiter,
    /// `subscription/verify/`: 30 a minute.
    pub subscription_verify: Limiter,
    /// `bank-transfer/`: 5 a minute.
    pub bank_transfer: Limiter,
}

impl Limits {
    /// `order/`'s rate before the factor.
    pub const ORDER: Rate = Rate::per_minute(10);
    /// The verifies' rate before the factor.
    pub const VERIFY: Rate = Rate::per_minute(30);
    /// `bank-transfer/`'s rate before the factor.
    pub const BANK_TRANSFER: Rate = Rate::per_minute(5);

    /// The limits times `factor`.
    #[must_use]
    pub fn new(factor: u32) -> Self {
        Self {
            order: Limiter::new("donate_order", Self::ORDER.times(factor)),
            verify: Limiter::new("donate_verify", Self::VERIFY.times(factor)),
            subscription: Limiter::new("donate_subscription", Self::ORDER.times(factor)),
            subscription_verify: Limiter::new("donate_subscription_verify", Self::VERIFY.times(factor)),
            bank_transfer: Limiter::new("donate_bank_transfer", Self::BANK_TRANSFER.times(factor)),
        }
    }
}

/// State of the donate routes.
#[derive(Clone)]
pub struct DonateState {
    /// Shared dependencies.
    pub core: Core,
    /// The routes' limits.
    pub limits: Limits,
}

impl DonateState {
    /// The state over `core`, its limits scaled by the throttle factor.
    pub fn new(core: Core) -> Self {
        let limits = Limits::new(core.settings.throttle_factor);
        Self { core, limits }
    }
}

/// Every donate route.
pub fn router(state: DonateState) -> Router {
    Router::new()
        .route(&format!("{PREFIX}/order/"), post(create::order))
        .route(&format!("{PREFIX}/verify/"), post(verify::one_time))
        .route(&format!("{PREFIX}/subscription/create/"), post(create::subscription))
        .route(&format!("{PREFIX}/subscription/verify/"), post(verify::recurring))
        .route(&format!("{PREFIX}/bank-transfer/"), post(bank::bank_transfer))
        .with_state(state)
}
