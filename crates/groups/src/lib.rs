//! Interest groups (wave 2): the admin list and one group's page, the list
//! of active groups, joining or leaving as a learner, requests for new
//! groups and a group's status.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `dashboard/ig/` | GET | login: active groups, others to their managers and requester; `?scope=lead` the caller's own | [`read`] |
//! | `dashboard/ig/get/{pk}/` | GET | the group's managers, any IG lead, its cluster's lead | [`read`] |
//! | `dashboard/ig/list/` | GET | anyone | [`read`] |
//! | `dashboard/ig/{pk}/join/` | POST | login | [`members`] |
//! | `dashboard/ig/{pk}/leave/` | DELETE | login | [`members`] |
//! | `dashboard/ig/request/` | GET | `ig.request`: own requests, anyone's for Admins | [`requests`] |
//! | `dashboard/ig/request/{pk}/` | PATCH | `ig.review` (Admins) | [`requests`] |
//! | `dashboard/ig/request/{pk}/` | DELETE | `ig.request`: own requests, any for Admins | [`requests`] |
//! | `dashboard/ig/{pk}/activate/`, `deactivate/` | POST | `ig.manage` (Admins, IG Lead) | [`lifecycle`] |
//! | `dashboard/ig/` | POST | `ig.manage` (Admins, IG Lead) | [`write::create`] |
//! | `dashboard/ig/request/` | POST | `ig.request` (Admins, Company) | [`write::create`] |
//! | `dashboard/ig/{pk}/`, `dashboard/ig/get/{pk}/` | PUT, PATCH | the group's managers; its `{code} IGLead` content only | [`write::edit`] |
//! | `dashboard/ig/{pk}/` | DELETE | `ig.delete` (Admins) | [`write::remove`] |
//! | `dashboard/ig/impact-projects/public/`, `dashboard/ig/{pk}/impact-projects/…` | see [`projects`] | | [`projects`] |
//!
//! The group's people's emails go to its managers only (W2-IGA-49). `csv/`
//! stays on Django (a spreadsheet file, as the task exports). The method and path pairs Django
//! answered with a crash (W2-IGA-1) and the crossed join and leave pairs
//! (W2-IGA-14) answer 405.
#![forbid(unsafe_code)]

pub mod access;
pub mod card;
pub mod lifecycle;
pub mod members;
pub mod projects;
pub mod read;
pub mod requests;
pub mod roles;
pub mod write;

use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{any, delete, get, patch, post, put};
use bytes::Bytes;
use moka::future::Cache;
use platform::Core;
use platform::envelope::ApiError;

/// State of the group routes.
#[derive(Clone)]
pub struct GroupsState {
    /// Shared dependencies.
    pub core: Core,
    /// `ig/list/` envelopes by Django's list version (10 minutes, as Django's).
    pub ig_list: Cache<i64, Bytes>,
}

platform::auth_from_core!(GroupsState);

impl GroupsState {
    /// Fresh state.
    pub fn new(core: Core) -> Self {
        Self { core, ig_list: Cache::builder().max_capacity(4).time_to_live(Duration::from_mins(10)).build() }
    }
}

/// Every group route.
pub fn router(state: GroupsState) -> Router {
    const IG: &str = "/api/v1/dashboard/ig";
    Router::new()
        .route(&format!("{IG}/"), get(read::list).post(write::create::create))
        .route(&format!("{IG}/{{pk}}/"), put(write::edit::put).delete(write::remove::remove))
        .route(&format!("{IG}/get/{{pk}}/"), get(read::one).patch(write::edit::patch))
        .route(&format!("{IG}/list/"), get(read::active))
        .route(&format!("{IG}/{{pk}}/join/"), post(members::join))
        .route(&format!("{IG}/{{pk}}/leave/"), delete(members::leave))
        .route(&format!("{IG}/request/"), get(requests::list).post(write::create::request))
        .route(&format!("{IG}/request/{{pk}}/"), patch(requests::review).delete(requests::cancel))
        .route(&format!("{IG}/{{pk}}/activate/"), post(lifecycle::activate))
        .route(&format!("{IG}/{{pk}}/deactivate/"), post(lifecycle::deactivate))
        .route(&format!("{IG}/csv/"), any(on_django))
        .route(&format!("{IG}/impact-projects/public/"), get(projects::read::public))
        .route(&format!("{IG}/{{pk}}/impact-projects/"), get(projects::read::list).post(projects::write::create))
        .route(
            &format!("{IG}/{{pk}}/impact-projects/{{project}}/"),
            patch(projects::write::patch).delete(projects::write::remove),
        )
        .route(
            &format!("{IG}/{{pk}}/impact-projects/{{project}}/image/"),
            post(projects::image::upload).layer(DefaultBodyLimit::max(projects::image::BODY_LIMIT)),
        )
        .with_state(state)
}

/// Routes Django keeps: named here so `{pk}` never takes them, answered as
/// routes Rust does not serve.
async fn on_django() -> ApiError {
    ApiError::NotFound
}
