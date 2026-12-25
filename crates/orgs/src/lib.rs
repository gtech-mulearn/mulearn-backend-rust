//! Organisations (wave 3): organisation records and their lists
//! ([`institute`]), departments ([`department`]), the requests for an
//! organisation the lists lack ([`request`]) and affiliations, under both
//! prefixes Django serves them on ([`affiliation`]). Each module merges its
//! routes in [`router`].
//!
//! | Route (under `dashboard/organisation/` unless named) | Methods | Access | Module |
//! |---|---|---|---|
//! | `institutes/{org_type}/`, `institutes/{org_type}/{district_id}/` | GET | public, per-client limit | [`institute::list`] |
//! | `institutes/{org_type}/csv/` | GET | Admins | [`institute::list`] |
//! | `institutes/info/{org_code}/`, `institutes/prefill/{org_code}/` | GET | Admins | [`institute::detail`] |
//! | `institutes/create/`, `institutes/edit/{org_code}/` | POST, PUT | Admins | [`institute::write`] |
//! | `institutes/delete/{org_code}/` | DELETE | Admins | [`institute::remove`] |
//! | `departments/`, `create/`, `edit/{department_id}/`, `delete/{department_id}/` | GET, POST, PUT, DELETE | Admins | [`department`] |
//! | `verify/list/`, `verify/{uorg_id}/` | GET, POST | Admins | [`request`] |
//! | `merge_organizations/{organisation_id}/` | GET, PATCH | Admins | [`merge`] |
//! | `transfer/` | POST | Admins, Manage Organization holders | [`merge::transfer`] |
//! | `import/`, `base-template/` | POST, GET | Admins | [`import`] |
//! | `protected/organisation/institutes/{type}/{district_name}/` | GET | partner key | [`partner`] |
//! | `protected/organisation/get-institutes/{district_name}/` | GET | public, per-client limit | [`partner`] |
//! | `dashboard/affiliation/`, `{affiliation_id}/` | GET, POST, PUT, DELETE | Admins | [`affiliation`] |
//! | `affiliation/list/`, `institutes/org/affiliation/show/`, `create/`, `edit/{id}/`, `delete/{id}/` | GET, POST, PUT, DELETE | Admins | [`affiliation`] |
//!
//! Nothing stays on Django. The organisation karma routes
//! (`karma-type/create/`, `karma-log/create/`) always failed there
//! (W3-ORG-2) and are not served, so they answer 405, as every method
//! Django always failed on does.
#![forbid(unsafe_code)]

pub mod affiliation;
pub mod department;
pub mod import;
pub mod institute;
pub mod kind;
pub mod merge;
pub mod partner;
pub mod request;
pub mod trail;

use axum::Router;
use axum::routing::MethodRouter;
use platform::Core;
use platform::throttle::Limiter;

/// State of the organisation routes.
#[derive(Clone)]
pub struct OrgsState {
    /// Shared dependencies.
    pub core: Core,
    /// The signup form's cached organisation and department lists
    /// (`accounts::lists`), dropped after every write here.
    pub signup_lists: accounts::lists::Cached,
    /// The public organisation lists' per-client limit.
    pub public: Limiter,
}

platform::auth_from_core!(OrgsState);

impl OrgsState {
    /// The state, sharing `signup_lists` with the account routes.
    pub fn new(core: Core, signup_lists: accounts::lists::Cached) -> Self {
        let public = institute::list::limiter(core.settings.throttle_factor);
        Self { core, signup_lists, public }
    }

    /// After a committed organisation or department write: the lists other
    /// routes keep are read again.
    pub fn changed(&self) {
        self.signup_lists.invalidate();
    }
}

/// `dashboard/organisation/` routes' prefix.
pub const ORGANISATION: &str = "/api/v1/dashboard/organisation";

/// Every organisation route.
pub fn router(state: OrgsState) -> Router {
    Router::new()
        .merge(affiliation::router())
        .merge(institute::router())
        .merge(department::router())
        .merge(request::router())
        .merge(merge::router())
        .merge(import::router())
        .merge(partner::router())
        .merge(refused())
        .with_state(state)
}

/// The organisation karma routes Django always failed on, after writing a
/// row (W3-ORG-2): known paths with no method, so each answers 405.
fn refused() -> Router<OrgsState> {
    Router::new()
        .route(&format!("{ORGANISATION}/karma-type/create/"), MethodRouter::new())
        .route(&format!("{ORGANISATION}/karma-log/create/"), MethodRouter::new())
}
