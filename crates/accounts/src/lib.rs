//! Account routes under `register/` (wave 2): signup, the signup form's
//! reference lists and place search, and the onboarding steps after signup.
//!
//! | Route (`register/…`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `role/list/`, `colleges/`, `department/list/`, `company/list/`, `country/list/`, `community/list/`, `area-of-interest/list/` | GET | anyone | [`lists`] |
//! | `state/list/`, `district/list/`, `schools/list/`, `college/list/` | POST | anyone | [`lists`] |
//! | `` (the prefix itself) | POST | anyone | [`register`] |
//! | `location/` | GET | anyone | [`location`] |
//! | `select-domains/`, `select-endgoals/` | POST | login | [`choices`] |
//! | `organization/create/` | POST | login | [`org_request`] |
//! | `connect-discord/start/`, `connect-discord/` | GET | login | [`discord`] |
//! | `user-country/`, `user-state/`, `user-zone/` | GET | anyone | [`places`] |
//! | `lc/user-validation/` | POST | login | [`lookups`] |
//! | `email-verification/` | POST | anyone (throttled) | [`lookups`] |
//!
//! And the account's own erasure, beside the profile routes:
//!
//! | Route (`dashboard/profile/…`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `` (the prefix itself) | DELETE | login | [`delete`] |
//! | `delete-code/` | POST | login | [`delete`] |
//!
//! And the referrals (wave 4):
//!
//! | Route (`dashboard/referral/…`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `` (the prefix itself) | GET | login | [`referral`] |
//! | `send-referral/` | POST | login | [`referral`] |
#![forbid(unsafe_code)]

pub mod choices;
pub mod delete;
pub mod discord;
pub mod lists;
pub mod location;
pub mod lookups;
pub mod org_request;
pub mod places;
pub mod referral;
pub mod register;

use axum::Router;
use axum::routing::{get, post};
use lists::Fixed;
use platform::Core;
use platform::throttle::Limiter;

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/register";

/// The profile routes' prefix, where the account's erasure lives (the
/// profile crate serves the prefix's GET and PATCH).
pub const PROFILE: &str = "/api/v1/dashboard/profile";

/// State of the account routes.
#[derive(Clone)]
pub struct AccountsState {
    /// Shared dependencies.
    pub core: Core,
    /// The fixed reference lists.
    pub lists: lists::Cached,
    /// Place searches per client.
    pub location: Limiter,
    /// Organisation requests per user.
    pub org_requests: Limiter,
    /// Discord codes tried per user.
    pub discord: Limiter,
    /// Signups per client.
    pub register: Limiter,
    /// Erasures and their codes per user.
    pub delete: Limiter,
    /// Referral invites per user.
    pub referrals: Limiter,
    /// Email checks per client.
    pub email_checks: Limiter,
    /// The `user-country/` answer, kept 60 s.
    pub countries: moka::future::Cache<(), bytes::Bytes>,
}

platform::auth_from_core!(AccountsState);

impl AccountsState {
    /// Fresh state.
    pub fn new(core: Core) -> Self {
        let factor = core.settings.throttle_factor;
        Self {
            lists: lists::Cached::default(),
            location: location::limiter(factor),
            org_requests: org_request::limiter(factor),
            discord: discord::limiter(factor),
            register: register::limiter(factor),
            delete: delete::limiter(factor),
            referrals: referral::limiter(factor),
            email_checks: lookups::email_limiter(factor),
            countries: places::country_cache(),
            core,
        }
    }
}

/// Every account route.
pub fn router(state: AccountsState) -> Router {
    let p = PREFIX;
    Router::new()
        .route(&format!("{p}/role/list/"), lists::fixed(Fixed::Roles))
        .route(&format!("{p}/colleges/"), lists::fixed(Fixed::Colleges))
        .route(&format!("{p}/department/list/"), lists::fixed(Fixed::Departments))
        .route(&format!("{p}/company/list/"), lists::fixed(Fixed::Companies))
        .route(&format!("{p}/country/list/"), lists::fixed(Fixed::Countries))
        .route(&format!("{p}/community/list/"), lists::fixed(Fixed::Communities))
        .route(&format!("{p}/area-of-interest/list/"), lists::fixed(Fixed::Interests))
        .route(&format!("{p}/state/list/"), post(lists::states))
        .route(&format!("{p}/district/list/"), post(lists::districts))
        .route(&format!("{p}/schools/list/"), post(lists::schools))
        .route(&format!("{p}/college/list/"), post(lists::colleges))
        .route(&format!("{p}/"), post(register::register))
        .route(&format!("{p}/location/"), get(location::search))
        .route(&format!("{p}/select-domains/"), post(choices::domains))
        .route(&format!("{p}/select-endgoals/"), post(choices::endgoals))
        .route(&format!("{p}/organization/create/"), post(org_request::create))
        .route(&format!("{p}/connect-discord/start/"), get(discord::start))
        .route(&format!("{p}/connect-discord/"), get(discord::connect))
        .route(&format!("{p}/user-country/"), get(places::countries))
        .route(&format!("{p}/user-state/"), get(places::states))
        .route(&format!("{p}/user-zone/"), get(places::zones))
        .route(&format!("{p}/lc/user-validation/"), post(lookups::lc_user))
        .route(&format!("{p}/email-verification/"), post(lookups::email_taken))
        .route(&format!("{PROFILE}/"), axum::routing::delete(delete::delete))
        .route(&format!("{PROFILE}/delete-code/"), post(delete::send))
        .route(&format!("{}/", referral::PREFIX), get(referral::list))
        .route(&format!("{}/send-referral/", referral::PREFIX), post(referral::send))
        .with_state(state)
}
