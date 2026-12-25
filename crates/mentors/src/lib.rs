//! μLearn mentors, part 1 (wave 4b): mentor scopes, the one grant and the
//! one revoke, applications, review, the Admin assignment, profiles, the
//! persona and the company-mentor routes (Django
//! `api/dashboard/mentor/mentor_views.py`, `admin_views.py`,
//! `analytics_views.py`, `persona_views.py`, the public availability view
//! and `api/dashboard/company/company_views.py` `CompanyMentor*`).
//!
//! The mentor routes are under `/api/v1/dashboard/mentor/`, the company
//! mentor routes under `/api/v1/dashboard/company/mentor/`. Methods a path
//! does not serve answer the platform's 405 envelope; `DELETE admin/assign/`
//! and `POST admin/assign/<muid>/` always failed on Django and are not
//! served (W4-MEN-1).
//!
//! What a mentor may act on comes from [`scopes`] only (W4-MEN-9). A grant
//! is given by [`grant::approve`] and taken by [`revoke::revoke`] (Q2).

#![forbid(unsafe_code)]

pub mod access;
pub mod admin;
pub mod applications;
pub mod company;
pub mod form;
pub mod grant;
pub mod igs;
pub mod links;
pub mod model;
pub mod notes;
pub mod overview;
pub mod persona;
pub mod profile;
pub mod profiles;
pub mod review;
pub mod revoke;
pub mod rows;
pub mod scopes;

use axum::Router;
use axum::routing::{delete, get, patch, post};
use platform::Core;

/// State of the mentor routes.
#[derive(Clone)]
pub struct MentorsState {
    /// Shared dependencies.
    pub core: Core,
    /// Overview metrics per scope (`mentor_dash_scope:{type}:{id}`, 15 min).
    pub overview: overview::Metrics,
}

platform::auth_from_core!(MentorsState);

impl MentorsState {
    /// The state over `core`.
    pub fn new(core: Core) -> Self {
        Self { core, overview: overview::metrics_cache() }
    }
}

/// A JSON body for unit tests.
#[cfg(test)]
pub(crate) fn test_body(v: serde_json::Value) -> platform::form::Body {
    match v {
        serde_json::Value::Object(map) => platform::form::Body::from_json(map),
        _ => panic!("a test body is an object"),
    }
}

/// Every mentor route of this part, and the company mentor routes.
pub fn router(state: MentorsState) -> Router {
    const M: &str = "/api/v1/dashboard/mentor";
    const C: &str = "/api/v1/dashboard/company/mentor";
    let m = |path: &str| format!("{M}/{path}");
    let c = |path: &str| format!("{C}/{path}");
    Router::new()
        .route(
            &m("register/"),
            post(applications::register::create).get(applications::register::own).patch(applications::update::update),
        )
        .route(&m("status/"), get(applications::status))
        .route(&m("change-company/"), post(applications::change::company))
        .route(
            &m("{mentor_id}/preferred-igs/"),
            get(applications::change::preferred_igs).patch(applications::change::request_igs),
        )
        .route(&m("list/"), get(review::list))
        .route(&m("roster/"), get(review::roster))
        .route(&m("change-requests/"), get(review::change_requests))
        .route(&m("detail/{mentor_id}/"), get(review::detail))
        .route(&m("verify/{mentor_id}/"), patch(review::verify::verify))
        .route(&m("{mentor_id}/grants/"), get(review::grants::list))
        .route(&m("{mentor_id}/grants/{grant_id}/"), delete(review::grants::revoke))
        .route(&m("admin/assign/"), post(admin::assign::assign))
        .route(&m("admin/assign/{user_muid}/"), delete(admin::assign::revoke))
        .route(&m("admin/deactivated/"), get(admin::active::deactivated))
        .route(&m("admin/deactivate/{user_mentor_id}/"), post(admin::active::deactivate))
        .route(&m("admin/reactivate/{user_mentor_id}/"), post(admin::active::reactivate))
        .route(&m("profile/"), get(profile::get).patch(profile::update))
        .route(&m("profile/completion/"), get(profile::completion))
        .route(&m("activity/"), get(profile::activity::list))
        .route(&m("analytics/personal/"), get(profile::analytics::personal))
        .route(&m("overview/"), get(overview::get))
        .route(&m("persona/current/"), get(persona::current))
        .route(&m("persona/status/"), get(persona::status))
        .route(&m("persona/switch/"), post(persona::switch))
        .route(&m("public/profile/{mentor_id}/"), get(profile::public::profile))
        .route(&m("public/availability/{mentor_id}/"), get(profile::public::availability))
        .route(&c("nominate/"), post(company::nominate))
        .route(&c("apply/"), post(company::apply))
        .route(&c("list/"), get(company::list))
        .with_state(state)
}
