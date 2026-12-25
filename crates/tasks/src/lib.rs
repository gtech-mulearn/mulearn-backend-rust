//! Tasks: staff task administration, task types, the review queue, IG-lead
//! submissions and the public task list (wave 2).
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `dashboard/task/list-task-type/` | GET; POST | login; `task.admin` | [`types`] |
//! | `dashboard/task/task-type/{id}/` | PUT, DELETE | `task.admin` | [`types`] |
//! | `dashboard/task/channel/`, `ig/`, `organization/`, `level/`, `task-types/` | GET | login | [`dropdowns`] |
//! | `dashboard/task/events/` | GET | `task.admin` | [`dropdowns`] |
//! | `dashboard/task/` | GET, POST | `task.manage` | [`staff::list`], [`staff::write`] |
//! | `dashboard/task/active/`, `inactive/` | GET | `task.manage` | [`staff::list`] |
//! | `dashboard/task/{id}/` | GET, PUT, DELETE | `task.manage` | [`staff::one`], [`staff::write`] |
//! | `dashboard/task/list/` | GET | anyone (a bad token is refused) | [`public`] |
//! | `dashboard/task/pending/` | GET | Admins, cluster leads | [`review::queue`] |
//! | `dashboard/task/{id}/review/` | PATCH | Admins, cluster leads | [`review::act`] |
//! | `dashboard/ig/tasks/` | GET, POST | IG leads | [`ig::list`], [`ig::write`] |
//! | `dashboard/ig/tasks/{id}/` | GET, PUT, PATCH, DELETE | IG leads of the task's group | [`ig::view`], [`ig::write`] |
//! | `dashboard/ig/tasks/{id}/history/` | GET | Admins, cluster leads, the group's leads | [`ig::history`] |
//! | `dashboard/events/manage/{id}/tasks/`, `…/meta/`, `…/{task_id}/` | GET, POST; GET; GET, PATCH, DELETE | the event's managers | [`event`] |
//! | `dashboard/events/tasks/` | GET | login | [`event::feed`] |
//!
//! [`karma`] is the award and removal helper every karma producer uses.
//!
//! `csv/`, `import/` and `base-template/` stay on Django (spreadsheet
//! files). The four method and path pairs Django routed but could not serve
//! answer 405 (W2-TSK-1).
#![forbid(unsafe_code)]

pub mod access;
pub mod changes;
pub mod dropdowns;
pub mod event;
pub mod fields;
pub mod ig;
pub mod karma;
pub mod notice;
pub mod public;
pub mod review;
pub mod row;
pub mod rules;
pub mod skills;
pub mod snapshot;
pub mod staff;
pub mod types;

use axum::Router;
use axum::routing::{any, get, patch, put};
use platform::Core;
use platform::envelope::ApiError;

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
    const IG: &str = "/api/v1/dashboard/ig/tasks";
    const EVENTS: &str = "/api/v1/dashboard/events";
    Router::new()
        .route(&format!("{BASE}/list-task-type/"), get(types::list).post(types::create))
        .route(&format!("{BASE}/task-type/{{id}}/"), put(types::edit).delete(types::remove))
        .route(&format!("{BASE}/channel/"), get(dropdowns::channels))
        .route(&format!("{BASE}/ig/"), get(dropdowns::igs))
        .route(&format!("{BASE}/organization/"), get(dropdowns::organizations))
        .route(&format!("{BASE}/level/"), get(dropdowns::levels))
        .route(&format!("{BASE}/task-types/"), get(dropdowns::task_types))
        .route(&format!("{BASE}/events/"), get(dropdowns::events))
        .route(&format!("{BASE}/"), get(staff::list::all).post(staff::write::create))
        .route(&format!("{BASE}/active/"), get(staff::list::active))
        .route(&format!("{BASE}/inactive/"), get(staff::list::inactive))
        .route(&format!("{BASE}/{{id}}/"), get(staff::one::get).put(staff::write::edit).delete(staff::write::remove))
        .route(&format!("{BASE}/list/"), get(public::list))
        .route(&format!("{BASE}/pending/"), get(review::queue::pending))
        .route(&format!("{BASE}/{{id}}/review/"), patch(review::act::review))
        .route(&format!("{BASE}/csv/"), any(on_django))
        .route(&format!("{IG}/"), get(ig::list::list).post(ig::write::create))
        .route(
            &format!("{IG}/{{id}}/"),
            get(ig::view::get).put(ig::write::put).patch(ig::write::patch).delete(ig::write::remove),
        )
        .route(&format!("{IG}/{{id}}/history/"), get(ig::history::list))
        .route(&format!("{EVENTS}/manage/{{id}}/tasks/"), get(event::list).post(event::write::create))
        .route(&format!("{EVENTS}/manage/{{id}}/tasks/meta/"), get(event::meta))
        .route(
            &format!("{EVENTS}/manage/{{id}}/tasks/{{task_id}}/"),
            get(event::detail).patch(event::write::patch).delete(event::write::remove),
        )
        .route(&format!("{EVENTS}/tasks/"), get(event::feed::feed))
        .route(&format!("{BASE}/import/"), any(on_django))
        .route(&format!("{BASE}/base-template/"), any(on_django))
        .with_state(state)
}

/// The spreadsheet routes Django keeps: named here so `{id}` never takes
/// them, answered as routes Rust does not serve.
async fn on_django() -> ApiError {
    ApiError::NotFound
}
