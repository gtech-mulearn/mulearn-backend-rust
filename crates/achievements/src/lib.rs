//! Achievements (wave 2): the catalog, the rules that make a user eligible,
//! claiming, the admin tools around issuing, and the public list of a
//! user's achievements.
//!
//! | Route (`dashboard/achievement/…`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `list/` | GET | login | [`achievement`] |
//! | `create/`, `update/{id}/`, `delete/{id}/` | POST, PUT, DELETE | `achievement.manage` | [`achievement`] |
//! | `eligible/`, `progress/` | GET | login | [`board`] |
//! | `simulate/{muid}/`, `debug/{muid}/{id}/` | GET | `achievement.manage` | [`board`] |
//! | `claim/{id}/` | POST | login | [`claim`] |
//! | `list/user/{muid}/` | GET | anyone; private profiles are unknown | [`holders`] |
//! | `issue-vc/` | POST | login (the holder) | [`holders`] |
//! | `rules/`, `rules/create/`, `rules/{id}/`, `rules/{id}/activate/`, `deactivate/` | GET, POST, PATCH | `achievement.manage` | [`rules`] |
//! | `manual-issue/`, `revoke/`, `audit/{muid}/`, `issued-log/` | POST, GET | `achievement.manage` | [`admin`] |
//! | `bulk-issue/`, `bulk-issue/template/` | POST, GET | `achievement.manage` | [`bulk`] |
//!
//! `achievement.manage` is verified Admins and holders of the
//! "Achievement Management" capability, as Django's
//! `capability_required(ACHIEVEMENT_MANAGEMENT)`. `bulk-claim/` (an
//! Api-Key route that queues a Celery job nobody calls) stays on Django.
#![forbid(unsafe_code)]

pub mod achievement;
pub mod admin;
pub mod board;
pub mod bulk;
pub mod claim;
pub mod conditions;
pub mod engine;
pub mod facts;
pub mod holders;
pub mod issue;
pub mod rules;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{any, delete, get, post, put};
use platform::Core;
use platform::envelope::ApiError;

/// State of the achievement routes.
#[derive(Clone)]
pub struct AchievementsState {
    /// Shared dependencies.
    pub core: Core,
}

platform::auth_from_core!(AchievementsState);

impl AchievementsState {
    /// Fresh state.
    pub fn new(core: Core) -> Self {
        Self { core }
    }
}

/// Every achievement route.
pub fn router(state: AchievementsState) -> Router {
    const A: &str = "/api/v1/dashboard/achievement";
    let upload = || DefaultBodyLimit::max(achievement::write::BODY_LIMIT);
    Router::new()
        .route(&format!("{A}/list/"), get(achievement::list))
        .route(&format!("{A}/create/"), post(achievement::write::create).layer(upload()))
        .route(&format!("{A}/update/{{id}}/"), put(achievement::write::update).layer(upload()))
        .route(&format!("{A}/delete/{{id}}/"), delete(achievement::delete))
        .route(&format!("{A}/eligible/"), get(board::eligible))
        .route(&format!("{A}/progress/"), get(board::progress))
        .route(&format!("{A}/simulate/{{muid}}/"), get(board::simulate))
        .route(&format!("{A}/debug/{{muid}}/{{id}}/"), get(board::debug))
        .route(&format!("{A}/claim/{{id}}/"), post(claim::claim))
        .route(&format!("{A}/list/user/{{muid}}/"), get(holders::public_list))
        .route(&format!("{A}/issue-vc/"), post(holders::issue_vc))
        .route(&format!("{A}/rules/"), get(rules::list))
        .route(&format!("{A}/rules/create/"), post(rules::create))
        .route(&format!("{A}/rules/{{id}}/"), get(rules::one).patch(rules::patch))
        .route(&format!("{A}/rules/{{id}}/activate/"), post(rules::activate))
        .route(&format!("{A}/rules/{{id}}/deactivate/"), post(rules::deactivate))
        .route(&format!("{A}/manual-issue/"), post(admin::manual_issue))
        .route(&format!("{A}/revoke/"), post(admin::revoke))
        .route(&format!("{A}/audit/{{muid}}/"), get(admin::audit))
        .route(&format!("{A}/issued-log/"), get(admin::issued_log))
        .route(&format!("{A}/bulk-issue/"), post(bulk::bulk_issue).layer(upload()))
        .route(&format!("{A}/bulk-issue/template/"), get(bulk::template))
        .route(&format!("{A}/bulk-claim/"), any(on_django))
        .with_state(state)
}

/// Routes Django keeps, answered as routes Rust does not serve.
async fn on_django() -> ApiError {
    ApiError::NotFound
}
