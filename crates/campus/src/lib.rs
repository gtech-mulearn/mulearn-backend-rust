//! Campus pages (wave 3): the verified-college and region scope with the one membership query
//! ([`scope`]), the zonal and district dashboards ([`region`]), the enabler workspace ([`enabler`]), the
//! campus pages of one college ([`college`]), the campus role writes ([`manage`]), the IG chapters
//! ([`chapters`]), the college's groups, circles, events and charts ([`activity`]), its social links and
//! showcase ([`social`]) and its sessions ([`sessions`]). One staff gate ([`staff`]) serves them all.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `dashboard/zonal/zonal-details/`, `top-districts/`, `student-level/`, `student-details/`, `student-details/csv/`, `college-details/`, `college-details/csv/` | GET | `zonal.dashboard`, own zone | [`region`] |
//! | `dashboard/district/district-details/`, `top-campus/`, `student-level/`, `student-details/`, `student-details/csv/`, `college-details/`, `college-details/csv/` | GET | `district.dashboard`, own district | [`region`] |
//! | `dashboard/enabler/home-summary/`, `reports/`, `campuses/`, `campuses/<campus_id>/review/` | GET | `enabler.workspace`, own verified campuses | [`enabler`] |
//! | `dashboard/enabler/campuses/<campus_id>/notes/` | GET, POST, PATCH, DELETE | `enabler.workspace`, own notes | [`enabler::notes`] |
//! | `dashboard/campus/home-summary/`, `member-funnel/`, `circle-health/`, `recent-activity/` | GET | login, own college | [`college::home`], [`college::circles`] |
//! | `dashboard/campus/campus-list/`, `student-level/[<org_id>/]`, `weekly-karma/[<org_id>/]` | GET | login | [`college::charts`] |
//! | `dashboard/campus/campus-details/`, `student-details/`, `student-details/csv/`, `students/<muid>/activity/` | GET | campus staff, own college | [`college`] |
//! | `dashboard/campus/<org_id>/`, `<org_id>/karma-by-cluster/`, `<org_id>/leaderboard/` | GET | login, any college | [`college::public`], [`college::leaderboard`] |
//! | `dashboard/campus/student-list/` | none (405) | | [`college`] |
//! | `dashboard/campus/change-student-type/<member_id>/`, `transfer-lead-role/`, `transfer-enabler-role/`, `transfer-ig-role/`, `assign-mentor/` | PATCH, POST, GET | `campus.manage`; the lead transfers the Campus Lead's | [`manage`] |
//! | `dashboard/campus/execom/`, `execom/<member_id>/`, `execom/roles/`, `execom/search/` | GET, POST, DELETE | campus staff reads, `campus.manage` writes | [`manage::execom`] |
//! | `dashboard/campus/ig-chapters/`, `ig-chapters/<chapter_id>/` | GET, POST, PATCH, DELETE | `campus.read` (GET), `campus.manage`, own college | [`chapters`] |
//! | `dashboard/campus/ig-chapters/<chapter_id>/join/`, `…/leave/` | POST, DELETE | a member of the chapter's college | [`chapters::members`] |
//! | `dashboard/campus/igs/`, `igs/<ig_id>/members/`, `learning-circles/`, `learning-circles/<circle_id>/members/`, `events/`, `events/distribution/`, `analytics/karma-trend/`, `analytics/growth/` | GET | `campus.read` or campus mentor, own college | [`activity`] |
//! | `dashboard/campus/social-links/`, `social-links/<link_id>/`, `showcase/` | PUT, DELETE, GET, PATCH | `campus.manage`; `campus.read` for GET | [`social`] |
//! | `dashboard/campus/sessions/list/` | GET | any login with a verified college | [`sessions`] |
#![forbid(unsafe_code)]

pub mod activity;
pub mod chapters;
pub mod college;
pub mod enabler;
pub mod fields;
pub mod manage;
pub mod region;
pub mod scope;
pub mod sessions;
pub mod social;
pub mod staff;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use moka::future::Cache;
use platform::Core;
use platform::throttle::Limiter;

use crate::scope::totals::{Group, Total};

/// How long a ranking of every zone or every district, and a region's details figures, are kept before they
/// are summed again. Django kept its (wrongly grouped) ranking 15 minutes in Redis; here one aggregate per kind
/// (and per region) a minute at most.
pub const RANKS_TTL: Duration = Duration::from_mins(1);

/// State of the campus routes.
#[derive(Clone)]
pub struct CampusState {
    /// Shared dependencies.
    pub core: Core,
    /// Every zone's or district's member karma, ranked ([`RANKS_TTL`]).
    pub ranks: Cache<Group, Arc<Vec<Total>>>,
    /// A zone's or district's details figures ([`RANKS_TTL`], [`region::details::kept`]).
    pub figures: Cache<region::details::Key, region::details::Figures>,
    /// Region CSV downloads per user ([`region::EXPORTS`]).
    pub exports: Limiter,
    /// Campus chart answers ([`activity::analytics::TTL`]).
    pub analytics: activity::analytics::Analytics,
}

platform::auth_from_core!(CampusState);

impl CampusState {
    /// Fresh state.
    pub fn new(core: Core) -> Self {
        let exports = region::limiter(core.settings.throttle_factor);
        Self {
            core,
            ranks: Cache::builder().max_capacity(2).time_to_live(RANKS_TTL).build(),
            figures: Cache::builder().max_capacity(10_000).time_to_live(RANKS_TTL).build(),
            exports,
            analytics: activity::analytics::cache(),
        }
    }
}

/// Every campus route.
pub fn router(state: CampusState) -> Router {
    let mut router = Router::new();
    for kind in region::Kind::BOTH {
        router = router.merge(region::router(kind));
    }
    router
        .merge(manage::router())
        .merge(enabler::router())
        .merge(college::router())
        .merge(chapters::router())
        .merge(activity::router())
        .merge(social::router())
        .merge(sessions::router())
        .with_state(state)
}
