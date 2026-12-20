//! Tasks: staff task administration, task types, the review queue, IG-lead
//! submissions and the public task list (wave 2).
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `dashboard/task/list-task-type/` | GET; POST | login; `task.admin` | [`types`] |
//! | `dashboard/task/task-type/{id}/` | PUT, DELETE | `task.admin` | [`types`] |
//! | `dashboard/task/channel/`, `ig/`, `organization/`, `level/`, `task-types/` | GET | login | [`dropdowns`] |
//! | `dashboard/task/events/` | GET | `task.admin` | [`dropdowns`] |
//!
//! `csv/`, `import/` and `base-template/` stay on Django (spreadsheet
//! files). The four method and path pairs Django routed but could not serve
//! answer 405 (W2-TSK-1).
#![forbid(unsafe_code)]

pub mod access;
pub mod dropdowns;
pub mod types;

use axum::Router;
use axum::routing::{get, put};
use platform::Core;

/// State of the task routes.
#[derive(Clone)]
pub struct TasksState {
    /// Shared dependencies.
    pub core: Core,
}

platform::auth_from_core!(TasksState);

/// Every task route.
pub fn router(state: TasksState) -> Router {
    const BASE: &str = "/api/v1/dashboard/task";
    Router::new()
        .route(&format!("{BASE}/list-task-type/"), get(types::list).post(types::create))
        .route(&format!("{BASE}/task-type/{{id}}/"), put(types::edit).delete(types::remove))
        .route(&format!("{BASE}/channel/"), get(dropdowns::channels))
        .route(&format!("{BASE}/ig/"), get(dropdowns::igs))
        .route(&format!("{BASE}/organization/"), get(dropdowns::organizations))
        .route(&format!("{BASE}/level/"), get(dropdowns::levels))
        .route(&format!("{BASE}/task-types/"), get(dropdowns::task_types))
        .route(&format!("{BASE}/events/"), get(dropdowns::events))
        .with_state(state)
}
