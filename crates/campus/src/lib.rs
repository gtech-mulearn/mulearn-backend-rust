//! Campus pages (wave 3): the verified-college and region scope with the one membership query
//! ([`scope`]), the zonal and district dashboards ([`region`]) and the enabler workspace ([`enabler`]).
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `dashboard/zonal/zonal-details/`, `top-districts/`, `student-level/`, `student-details/`, `student-details/csv/`, `college-details/`, `college-details/csv/` | GET | `zonal.dashboard`, own zone | [`region`] |
//! | `dashboard/district/district-details/`, `top-campus/`, `student-level/`, `student-details/`, `student-details/csv/`, `college-details/`, `college-details/csv/` | GET | `district.dashboard`, own district | [`region`] |
//! | `dashboard/enabler/home-summary/`, `reports/`, `campuses/`, `campuses/<campus_id>/review/` | GET | `enabler.workspace`, own verified campuses | [`enabler`] |
//! | `dashboard/enabler/campuses/<campus_id>/notes/` | GET, POST, PATCH, DELETE | `enabler.workspace`, own notes | [`enabler::notes`] |
#![forbid(unsafe_code)]

pub mod enabler;
pub mod region;
pub mod scope;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use moka::future::Cache;
use platform::Core;
use platform::throttle::Limiter;

use crate::scope::totals::{Group, Total};

/// How long a ranking of every zone or every district is kept before it is summed again. Django kept its
/// (wrongly grouped) ranking 15 minutes in Redis; here one aggregate per kind a minute at most.
pub const RANKS_TTL: Duration = Duration::from_mins(1);

/// State of the campus routes.
#[derive(Clone)]
pub struct CampusState {
    /// Shared dependencies.
    pub core: Core,
    /// Every zone's or district's member karma, ranked ([`RANKS_TTL`]).
    pub ranks: Cache<Group, Arc<Vec<Total>>>,
    /// Region CSV downloads per user ([`region::EXPORTS`]).
    pub exports: Limiter,
}

platform::auth_from_core!(CampusState);

impl CampusState {
    /// Fresh state.
    pub fn new(core: Core) -> Self {
        let exports = region::limiter(core.settings.throttle_factor);
        Self { core, ranks: Cache::builder().max_capacity(2).time_to_live(RANKS_TTL).build(), exports }
    }
}

/// Every campus route.
pub fn router(state: CampusState) -> Router {
    let mut router = Router::new();
    for kind in region::Kind::BOTH {
        router = router.merge(region::router(kind));
    }
    router.merge(enabler::router()).with_state(state)
}
