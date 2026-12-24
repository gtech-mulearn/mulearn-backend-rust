//! Account routes under `register/` (wave 2): the signup form's reference
//! lists and place search, and the onboarding steps after signup.
//!
//! | Route (`register/…`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `role/list/`, `colleges/`, `department/list/`, `company/list/`, `country/list/`, `community/list/`, `area-of-interest/list/` | GET | anyone | [`lists`] |
//! | `state/list/`, `district/list/`, `schools/list/`, `college/list/` | POST | anyone | [`lists`] |
//! | `location/` | GET | anyone | [`location`] |
//! | `select-domains/`, `select-endgoals/` | POST | login | [`choices`] |
//! | `organization/create/` | POST | login | [`org_request`] |
//! | `connect-discord/start/`, `connect-discord/` | GET | login | [`discord`] |
#![forbid(unsafe_code)]

pub mod choices;
pub mod discord;
pub mod lists;
pub mod location;
pub mod org_request;

use axum::Router;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use lists::Fixed;
use platform::Core;
use platform::envelope::ApiResult;
use platform::form::Body;
use platform::throttle::Limiter;

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/register";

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
        .route(&format!("{p}/location/"), get(location::search))
        .route(&format!("{p}/select-domains/"), post(choices::domains))
        .route(&format!("{p}/select-endgoals/"), post(choices::endgoals))
        .route(&format!("{p}/organization/create/"), post(org_request::create))
        .route(&format!("{p}/connect-discord/start/"), get(discord::start))
        .route(&format!("{p}/connect-discord/"), get(discord::connect))
        .with_state(state)
}

/// The request body, or DRF's 400 when it is not an object (W2-REG-16:
/// Django answered 500).
fn body(headers: &HeaderMap, bytes: &[u8]) -> ApiResult<Body> {
    let body = Body::parse(headers, bytes)?;
    match body.shape_errors() {
        Some(e) => Err(e.into_general_error()),
        None => Ok(body),
    }
}
