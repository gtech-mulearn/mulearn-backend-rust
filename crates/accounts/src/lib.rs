//! Account routes under `register/` (wave 2): the signup form's reference
//! lists and place search.
//!
//! | Route (`register/…`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `role/list/`, `colleges/`, `department/list/`, `company/list/`, `country/list/`, `community/list/`, `area-of-interest/list/` | GET | anyone | [`lists`] |
//! | `state/list/`, `district/list/`, `schools/list/`, `college/list/` | POST | anyone | [`lists`] |
//! | `location/` | GET | anyone | [`location`] |
#![forbid(unsafe_code)]

pub mod lists;
pub mod location;

use axum::Router;
use axum::routing::{get, post};
use lists::Fixed;
use platform::Core;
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
}

impl AccountsState {
    /// Fresh state.
    pub fn new(core: Core) -> Self {
        let location = location::limiter(core.settings.throttle_factor);
        Self { core, lists: lists::Cached::default(), location }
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
        .with_state(state)
}
