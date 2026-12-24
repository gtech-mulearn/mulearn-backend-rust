//! Role management (wave 3): Django's `api/dashboard/roles/`
//! (`dash_roles_views.py`). Every route needs `role.manage` (Admins).
//!
//! | Route | Methods | Module |
//! |---|---|---|
//! | `dashboard/roles/` | GET (paged list), POST (create) | [`list`], [`write`] |
//! | `dashboard/roles/{roles_id}/` | PATCH, DELETE | [`write`] |
//! | `dashboard/roles/csv/` | GET | [`list`] |
//! | `dashboard/roles/user-role/{role_id}/` | GET (the role's holders) | [`holders`] |
//! | `dashboard/roles/bulk-assign/{role_id}/` | GET (holders with pictures), PATCH (bulk removal) | [`holders`], [`bulk`] |
//!
//! Granting stays on Django until the intern, mentor and company modules
//! move (discovery D, Q7): `POST`/`DELETE user-role/`, `POST`/`PUT
//! bulk-assign/{role_id}/`, `POST bulk-assign-excel/` and `GET
//! base-template/`. Those paths are named here only so `{roles_id}` never
//! takes them; Rust answers them as routes it does not serve. The method and
//! path pairs Django always failed on answer 405 (W3-ROL-1), the whole
//! `bulk-assign/` collection included.
#![forbid(unsafe_code)]

pub mod bulk;
pub mod holders;
pub mod list;
pub mod row;
pub mod system;
pub mod write;

use axum::Router;
use axum::routing::{MethodRouter, get, patch, post};
use platform::Core;
use platform::envelope::ApiError;

/// State of the role routes.
#[derive(Clone)]
pub struct RolesState {
    /// Shared dependencies.
    pub core: Core,
}

platform::auth_from_core!(RolesState);

/// The routes' prefix.
const R: &str = "/api/v1/dashboard/roles";

/// Every role route.
pub fn router(state: RolesState) -> Router {
    Router::new()
        .route(&format!("{R}/"), get(list::list).post(write::create))
        .route(&format!("{R}/csv/"), get(list::csv))
        .route(&format!("{R}/{{roles_id}}/"), patch(write::patch).delete(write::delete))
        .route(&format!("{R}/user-role/{{role_id}}/"), get(holders::search))
        .route(
            &format!("{R}/bulk-assign/{{role_id}}/"),
            get(holders::bulk).patch(bulk::remove).post(on_django).put(on_django),
        )
        .route(&format!("{R}/user-role/"), post(on_django).delete(on_django))
        .route(&format!("{R}/bulk-assign-excel/"), post(on_django))
        .route(&format!("{R}/base-template/"), get(on_django))
        // Django routed every method here to a handler that always failed.
        .route(&format!("{R}/bulk-assign/"), MethodRouter::new())
        .with_state(state)
}

/// Routes Django keeps: named here so `{roles_id}` never takes them,
/// answered as routes Rust does not serve.
async fn on_django() -> ApiError {
    ApiError::NotFound
}
