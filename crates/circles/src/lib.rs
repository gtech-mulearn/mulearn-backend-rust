//! Learning circles (wave 4): Django's `api/dashboard/learningcircle/`
//! (`learningcircle_views.py`, `learningcircle_serializer.py`). Circles
//! ([`circles`]), membership, invites and the lead ([`membership`]),
//! meetings and attendance ([`meetings`]), reports and their karma
//! ([`reports`]). Each module merges its routes in [`router`].
//!
//! | Route (under `dashboard/learningcircle/`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `list/`, `create/` | GET, POST | login | [`circles::list`], [`circles::write`] |
//! | `info/{id}/`, `edit/{id}/`, `delete/{id}/` | GET; PUT, DELETE | login; creator | [`circles::detail`], [`circles::write`] |
//! | `members/{id}/` | GET | public | [`circles::roster`] |
//! | `user-circles/` | GET | login | [`membership::mine`] |
//! | `join/{id}/` | POST; GET, PATCH | login; lead | [`membership::join`] |
//! | `invite/{id}/`, `members/add/{id}/`, `invite/sent/{id}/` | POST, GET | lead | [`membership::invite`] |
//! | `invite/status/`, `invite/status/{link_id}/` | GET, POST | the invitee | [`membership::answer`] |
//! | `transfer-lead/{id}/`, `members/remove/{id}/`, `leave/{id}/` | POST, DELETE | lead; member | [`membership::members`] |
//! | `meeting/create/{id}/`, `meeting/edit/{id}/`, `meeting/delete/{id}/` | POST, PUT, DELETE | lead | [`meetings::write`] |
//! | `meeting/info/{id}/` | GET | login | [`meetings::info`] |
//! | `meeting/list/{id}/`, `meeting/list/`, `meeting/list-public/` | GET | public; login; public | [`meetings::feeds`] |
//! | `meeting/rsvp/{id}/`, `meeting/join/{id}/`, `meeting/leave/{id}/` | POST, DELETE | member | [`meetings::attend`] |
//! | `meeting/attendee-report/{id}/` | GET, POST, DELETE | the attendee | [`reports::attendee`] |
//! | `meeting/report/{id}/`, `meeting/report/export/{id}/` | GET, POST, DELETE | meeting creator or lead | [`reports::meeting`], [`reports::export`] |
//!
//! The 11 method and path pairs Django routes but cannot serve (W4-LC-1)
//! are not registered, so they answer 405.
#![forbid(unsafe_code)]

pub mod access;
pub mod circles;
pub mod karma;
pub mod meetings;
pub mod membership;
pub mod people;
pub mod reports;

use axum::Router;
use platform::Core;
use platform::throttle::Limiter;

/// State of the learning circle routes.
#[derive(Clone)]
pub struct CirclesState {
    /// Shared dependencies.
    pub core: Core,
    /// The per-lead daily cap on invitations (W4-LC-19).
    pub invites: Limiter,
}

platform::auth_from_core!(CirclesState);

impl CirclesState {
    /// The state, with the invitation cap scaled by the throttle factor.
    pub fn new(core: Core) -> Self {
        let invites = Limiter::new("lc_invites", membership::invite::RATE.times(core.settings.throttle_factor));
        Self { core, invites }
    }
}

/// `dashboard/learningcircle/` routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/learningcircle";

/// Every learning circle route.
pub fn router(state: CirclesState) -> Router {
    Router::new()
        .merge(circles::router())
        .merge(membership::router())
        .merge(meetings::router())
        .merge(reports::router())
        .with_state(state)
}
