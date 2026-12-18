//! Reference data: location lists, colleges and community partners.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `dashboard/location/{countries,states,zones}/list/` | GET | public | [`lists`] |
//! | `public/list/{country,state,district,college}/` | GET | public | [`lists`] |
//! | `dashboard/college/`, `dashboard/college/{id}/` | GET | public | [`colleges`] |
//! | `dashboard/college/change-college/` | PATCH | login | [`college_change`] |
//! | `dashboard/location/{countries,states,zones,districts}/`, `.../{id}/` | GET, POST, PATCH, DELETE | `location.read`, `location.write` | [`locations`] |
//! | `dashboard/community-partner/`, `.../{id}/` | GET; POST, PATCH, DELETE | public; `community_partner.write` | [`partners`] |
#![forbid(unsafe_code)]

pub mod college_change;
pub mod colleges;
pub mod lists;
pub mod locations;
pub mod partners;

use axum::Router;
use axum::extract::FromRef;
use axum::routing::{get, patch};
use platform::Core;

/// State of the catalog routes.
#[derive(Clone)]
pub struct CatalogState {
    /// Shared dependencies.
    pub core: Core,
    /// Serialized dropdown envelopes (60 s).
    pub dropdowns: lists::Dropdowns,
}

impl FromRef<CatalogState> for platform::auth::AuthService {
    fn from_ref(s: &CatalogState) -> Self {
        s.core.auth.clone()
    }
}

impl CatalogState {
    /// Fresh state with empty caches.
    pub fn new(core: Core) -> Self {
        Self { core, dropdowns: lists::Dropdowns::new() }
    }
}

/// Every catalog route.
pub fn router(state: CatalogState) -> Router {
    const L: &str = "/api/v1/dashboard/location";
    const P: &str = "/api/v1/public/list";
    const C: &str = "/api/v1/dashboard/college";
    Router::new()
        .route(&format!("{L}/countries/list/"), get(lists::countries_dropdown))
        .route(&format!("{L}/states/list/"), get(lists::states_dropdown))
        .route(&format!("{L}/zones/list/"), get(lists::zones_dropdown))
        .route(&format!("{P}/country/"), get(lists::public_countries))
        .route(&format!("{P}/state/"), get(lists::public_states))
        .route(&format!("{P}/district/"), get(lists::public_districts))
        .route(&format!("{P}/college/"), get(lists::public_colleges))
        .route(&format!("{C}/"), get(colleges::list))
        .route(&format!("{C}/change-college/"), patch(college_change::change))
        .route(&format!("{C}/{{id}}/"), get(colleges::one))
        .merge(locations::router())
        .merge(partners::router())
        .with_state(state)
}
