//! Events: the one visibility rule and the public event reads.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `public/events/` | GET | public, a login widens what is shown | [`public`] |
//! | `public/events/featured/` | GET | same | [`public`] |
//! | `public/events/{id}/` | GET | same | [`public`], [`detail`] |
//!
//! [`visibility`] is shared with the calendars (ADR 0030).
#![forbid(unsafe_code)]

pub mod detail;
pub mod filters;
pub mod public;
pub mod rows;
pub mod sql;
pub mod visibility;

use axum::Router;
use axum::extract::FromRef;
use axum::routing::get;
use platform::Core;

/// State of the event routes.
#[derive(Clone)]
pub struct EventsState {
    /// Shared dependencies.
    pub core: Core,
}

impl FromRef<EventsState> for platform::auth::AuthService {
    fn from_ref(s: &EventsState) -> Self {
        s.core.auth.clone()
    }
}

/// Every event route.
pub fn router(state: EventsState) -> Router {
    Router::new()
        .route("/api/v1/public/events/", get(public::list))
        .route("/api/v1/public/events/featured/", get(public::featured))
        .route("/api/v1/public/events/{id}/", get(public::detail))
        .with_state(state)
}
