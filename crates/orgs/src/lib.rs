//! Organisations (wave 3). Today: affiliations, under both prefixes Django
//! serves them on ([`affiliation`]). Organisation records, departments and
//! organisation verification join as sibling modules, each merging its
//! routes in [`router`].
//!
//! | Route | Methods | Module |
//! |---|---|---|
//! | `dashboard/affiliation/` | GET (paged list), POST | [`affiliation`] |
//! | `dashboard/affiliation/{affiliation_id}/` | PUT, DELETE | [`affiliation`] |
//! | `dashboard/organisation/affiliation/list/` | GET | [`affiliation`] |
//! | `dashboard/organisation/institutes/org/affiliation/show/`, `create/` | GET (paged options), POST | [`affiliation`] |
//! | `dashboard/organisation/institutes/org/affiliation/edit/{affiliation_id}/`, `delete/{affiliation_id}/` | PUT, DELETE | [`affiliation`] |
#![forbid(unsafe_code)]

pub mod affiliation;

use axum::Router;
use platform::Core;

/// State of the organisation routes.
#[derive(Clone)]
pub struct OrgsState {
    /// Shared dependencies.
    pub core: Core,
}

platform::auth_from_core!(OrgsState);

/// `dashboard/organisation/` routes' prefix.
pub const ORGANISATION: &str = "/api/v1/dashboard/organisation";

/// Every organisation route.
pub fn router(state: OrgsState) -> Router {
    Router::new().merge(affiliation::router()).with_state(state)
}
