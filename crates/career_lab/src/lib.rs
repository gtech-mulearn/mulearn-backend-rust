//! μLearn career lab: the staff side of the hiring posts (Django
//! `api/dashboard/career_lab/career_lab_views.py`). The public lists of the
//! same posts are `site::careers`; both read and write their rows through
//! it, so the two agree.
//!
//! | Path (under `/api/v1/dashboard/career-lab/`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `hiring/` | GET, POST | `career_lab.view`, `career_lab.create` | [`admin`] (`HiringAPI`) |
//! | `hiring/csv/` | GET, POST | `career_lab.export`, `career_lab.import` | [`admin::export`], [`import`] (`HiringCSVAPI`) |
//! | `hiring/{hiring_id}/` | GET, PUT, DELETE | `career_lab.view`, `career_lab.edit`, `career_lab.delete` | [`admin`] (`HiringDetailAPI`) |
//!
//! Every `career_lab.*` action is Django's `@role_required([ADMIN, ASSOCIATE])`.
//! Django writes no audit rows here, and neither does this crate.
#![forbid(unsafe_code)]

pub mod admin;
pub mod csv;
pub mod form;
pub mod import;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::get;
use platform::Core;

/// What the career lab routes share.
#[derive(Clone)]
pub struct CareerLabState {
    /// Shared dependencies.
    pub core: Core,
}

platform::auth_from_core!(CareerLabState);

/// The routes' prefix.
pub const HIRING: &str = "/api/v1/dashboard/career-lab/hiring";

/// Every career lab route; `hiring/csv/` wins over `hiring/{hiring_id}/`.
pub fn router(state: CareerLabState) -> Router {
    Router::new()
        .route(&format!("{HIRING}/"), get(admin::list).post(admin::create))
        .route(
            &format!("{HIRING}/csv/"),
            get(admin::export).post(import::import).layer(DefaultBodyLimit::max(import::BODY_LIMIT)),
        )
        .route(&format!("{HIRING}/{{hiring_id}}/"), get(admin::detail).put(admin::update).delete(admin::remove))
        .with_state(state)
}
