//! μLearn companies, part 1 (wave 4b): who acts for a company, the
//! company lifecycle, registration, profiles, co-admins, jobs and
//! applications (Django `api/dashboard/company/company_views.py`,
//! `job_views.py` and their serializers).
//!
//! Every route is under `/api/v1/dashboard/company/`. Methods a path does not
//! serve answer the platform's 405 envelope. `jobs/all/` is the public job
//! board and lives in `site` (`site::jobs`).
//!
//! | Path | Methods | Who |
//! |---|---|---|
//! | `register/` | POST, PATCH | the user |
//! | `status/` | GET | the user |
//! | `profile/` | GET, PATCH | the owner, a co-admin or a mentor (GET); the owner (PATCH) |
//! | `profile/public/{slug}/`, `.../jobs/` | GET | anyone (cached, limited) |
//! | `summary/`, `list/`, `{company_id}/`, `verify/{company_id}/` | GET, PATCH | Admins |
//! | `deactivate/` | POST | the owner |
//! | `{company_id}/deactivate/`, `{company_id}/reactivate/` | POST | Admins |
//! | `admin-link/...` | POST, GET, DELETE | the owner, invitees, co-admins |
//! | `jobs/...` | GET, POST, PATCH, DELETE | [`actor`] rules (owner ruling Q1) |
//! | `jobs/{id}/view/` | POST | anyone |
//! | `jobs/{id}/apply/`, `jobs/{id}/applications/` | POST, GET | learners (POST); actors (GET) |
//! | `applications/...` | GET, PATCH, DELETE | the applicant; actors (status) |

#![forbid(unsafe_code)]

pub mod actor;
pub mod admin;
pub mod analytics;
pub mod applications;
pub mod collab;
pub mod company_tasks;
pub mod deactivation;
pub mod delegates;
pub mod feedback;
pub mod form;
pub mod impact;
pub mod jobs;
pub mod lifecycle;
pub mod profile;
pub mod public;
pub mod register;
pub mod report;
pub mod rows;
pub mod slug;
pub mod sponsor;
pub mod staff;
pub mod talent;
pub mod templates;

use axum::Router;
use axum::routing::{delete, get, patch, post};
use platform::Core;
use platform::throttle::Limiter;

/// State of the company routes.
#[derive(Clone)]
pub struct CompaniesState {
    /// Shared dependencies.
    pub core: Core,
    /// Public profile answers by slug (60 s).
    pub profiles: public::Answers<String>,
    /// Public job lists by slug and query (60 s).
    pub public_jobs: public::Answers<(String, String)>,
    /// The public profile's per-client limit.
    pub profile_limit: Limiter,
    /// The public job list's per-client limit.
    pub jobs_limit: Limiter,
}

platform::auth_from_core!(CompaniesState);

impl CompaniesState {
    /// The state over `core`.
    pub fn new(core: Core) -> Self {
        let factor = core.settings.throttle_factor;
        Self {
            core,
            profiles: public::answers(),
            public_jobs: public::answers(),
            profile_limit: public::limiter("company_profile", factor),
            jobs_limit: public::limiter("company_public_jobs", factor),
        }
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

/// The part 2 routes. Their one-segment paths (`mulearners/`, `feedback/`,
/// `tasks/`, ...) are literal, so they win over `{company_id}/`.
fn part_two() -> Router<CompaniesState> {
    const C: &str = "/api/v1/dashboard/company";
    let r = |path: &str| format!("{C}/{path}");
    Router::new()
        .route(&r("mulearners/"), get(talent::directory::list))
        .route(&r("mulearners/shortlist/"), get(talent::shortlist::list).post(talent::shortlist::add))
        .route(&r("mulearners/shortlist/{user_id}/"), delete(talent::shortlist::remove))
        .route(&r("home-summary/"), get(analytics::home::summary))
        .route(&r("analytics/gigs/"), get(analytics::work::gigs))
        .route(&r("analytics/tasks/"), get(analytics::work::tasks))
        .route(&r("talent-pool/analytics/"), get(analytics::pool::analytics))
        .route(&r("talent-pool/insights/"), get(analytics::pool::insights))
        .route(&r("analytics/campus/"), get(analytics::campus::breakdown))
        .route(&r("analytics/campus/trend/"), get(analytics::trend::trend))
        .route(&r("feedback/"), post(feedback::submit))
        .route(&r("feedback/list/"), get(report::list))
        .route(&r("impact-report/"), get(report::impact_report))
        .route(&r("impact-report/publish/"), patch(report::publish))
        .route(&r("collaborations/"), get(collab::own::list).post(collab::own::create))
        .route(&r("collaborations/discover/"), get(collab::answer::discover))
        .route(&r("collaborations/incoming/"), get(collab::answer::incoming))
        .route(&r("collaborations/{collaboration_id}/respond/"), post(collab::answer::respond))
        .route(&r("collaborations/{collaboration_id}/"), delete(collab::own::withdraw))
        .route(&r("ig-sponsorship/pending/"), get(sponsor::pending))
        .route(&r("ig-sponsorship/{ig_id}/"), post(sponsor::request))
        .route(&r("ig-sponsorship/{ig_id}/review/"), patch(sponsor::review))
        .route(&r("ig-sponsorship/{ig_id}/metrics/"), get(sponsor::metrics))
        .route(&r("events/templates/"), get(templates::events).post(templates::save_event))
        .route(&r("events/templates/{template_id}/"), delete(templates::delete_event))
        .route(&r("tasks/templates/"), get(templates::tasks).post(templates::save_task))
        .route(&r("tasks/templates/{template_id}/"), delete(templates::delete_task))
        .route(&r("tasks/"), get(company_tasks::list).post(company_tasks::write::create))
        .route(
            &r("tasks/{task_id}/"),
            get(company_tasks::detail)
                .put(company_tasks::write::put)
                .patch(company_tasks::write::patch)
                .delete(company_tasks::write::remove),
        )
}

/// Every company route.
pub fn router(state: CompaniesState) -> Router {
    const C: &str = "/api/v1/dashboard/company";
    let r = |path: &str| format!("{C}/{path}");
    Router::new()
        .route(&r("register/"), post(register::create).patch(register::update))
        .route(&r("status/"), get(register::status))
        .route(&r("profile/"), get(profile::get).patch(profile::update))
        .route(&r("profile/public/{slug}/"), get(public::profile))
        .route(&r("profile/public/{slug}/jobs/"), get(public::jobs))
        .route(&r("summary/"), get(admin::summary))
        .route(&r("list/"), get(admin::list))
        .route(&r("verify/{company_id}/"), patch(admin::verify))
        .route(&r("deactivate/"), post(deactivation::own))
        .route(&r("{company_id}/"), get(admin::detail))
        .route(&r("{company_id}/deactivate/"), post(deactivation::by_admin))
        .route(&r("{company_id}/reactivate/"), post(deactivation::reactivate))
        .route(&r("admin-link/"), post(delegates::invite))
        .route(&r("admin-link/list/"), get(delegates::list))
        .route(&r("admin-link/invitations/"), get(delegates::invitations))
        .route(&r("admin-link/{link_id}/respond/"), post(delegates::respond))
        .route(&r("admin-link/{link_id}/leave/"), delete(delegates::leave))
        .route(&r("admin-link/{link_id}/"), delete(delegates::revoke))
        .route(&r("jobs/"), get(jobs::read::list).post(jobs::write::create))
        .route(&r("jobs/pending/"), get(jobs::read::pending))
        .route(&r("jobs/{job_id}/"), get(jobs::read::detail).patch(jobs::write::update).delete(jobs::write::delete))
        .route(&r("jobs/{job_id}/approve/"), post(jobs::review::approve))
        .route(&r("jobs/{job_id}/reject/"), post(jobs::review::reject))
        .route(&r("jobs/{job_id}/request-changes/"), post(jobs::review::request_changes))
        .route(&r("jobs/{job_id}/view/"), post(jobs::stats::view))
        .route(&r("jobs/{job_id}/analytics/"), get(jobs::stats::analytics))
        .route(&r("jobs/{job_id}/apply/"), post(applications::apply::apply).get(applications::manage::applicants))
        .route(
            &r("jobs/{job_id}/applications/"),
            get(applications::manage::applicants).post(applications::apply::apply),
        )
        .route(&r("applications/me/"), get(applications::mine::list))
        .route(&r("applications/{app_id}/status/"), patch(applications::manage::status))
        .route(&r("applications/{app_id}/withdraw/"), delete(applications::mine::withdraw))
        .route(&r("applications/{app_id}/resubmit/"), patch(applications::mine::resubmit))
        .merge(part_two())
        .with_state(state)
}
