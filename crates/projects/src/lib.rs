//! Projects and problem statements: learners' project showcase and the
//! company, admin and learner sides of problem statements.
//!
//! | Route (under `/api/v1/dashboard/`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `projects/`, `projects/{id}/` | GET, POST; GET, PUT, DELETE | login; owner edits, owner or Admins delete | [`projects`] |
//! | `projects/{id}/status/`, `projects/{id}/members/…` | PATCH; GET, POST, DELETE | owner (a member may leave) | [`projects`] |
//! | `projects/vote/…`, `projects/comment/…` | POST, DELETE; POST, PUT, DELETE | login, published projects | [`projects`] |
//! | `problem-statements/company/…` | GET, POST, PATCH, DELETE | `company.workspace` and a verified company of the caller's | [`statements`] |
//! | `problem-statements/admin/…` | GET, POST, PATCH, DELETE | `problem_statement.admin` | [`statements`] |
//! | `problem-statements/`, `problem-statements/{id}/` | GET | public (a login adds `my_interaction`) | [`statements`] |
//! | `problem-statements/{id}/interaction/…`, `…/submission/` | GET, PUT, DELETE | login | [`statements`] |
//!
//! This is not the `groups` crate's `projects` module, which serves interest
//! group impact projects.
#![forbid(unsafe_code)]

pub mod notices;
pub mod projects;
pub mod safe_url;
pub mod statements;

use axum::Router;
use platform::Core;

/// State of the project and problem statement routes.
#[derive(Clone)]
pub struct ProjectsState {
    /// Shared dependencies.
    pub core: Core,
}

platform::auth_from_core!(ProjectsState);

/// Every project and problem statement route.
pub fn router(state: ProjectsState) -> Router {
    Router::new().merge(projects::router()).merge(statements::router()).with_state(state)
}
