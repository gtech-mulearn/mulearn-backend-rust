//! Role management (wave 3): Django's `api/dashboard/roles/`
//! (`dash_roles_views.py`). Every route needs `role.manage` (Admins).
//!
//! | Route | Methods | Module |
//! |---|---|---|
//! | `dashboard/roles/` | GET (paged list), POST (create) | [`list`], [`write`] |
//! | `dashboard/roles/{roles_id}/` | PATCH, DELETE | [`write`] |
//! | `dashboard/roles/csv/` | GET | [`list`] |
//! | `dashboard/roles/user-role/{role_id}/` | GET (the role's holders) | [`holders`] |
//! | `dashboard/roles/bulk-assign/{role_id}/` | GET (holders with pictures), PUT (the others), POST (bulk grant), PATCH (bulk removal) | [`holders`], [`grant::many`], [`bulk`] |
//! | `dashboard/roles/user-role/` | POST (grant), DELETE (removal) | [`grant::single`] |
//! | `dashboard/roles/bulk-assign-excel/` | POST (sheet import) | [`grant::excel`] |
//! | `dashboard/roles/base-template/` | GET (the sheet template) | [`grant::excel`] |
//!
//! The access editor (`dashboard/access/`, `me/access`; roles-as-data
//! plan, steps 4, 8 and 9) is in [`access`].
//!
//! Every grant and single removal goes through [`grant`], which routes by
//! title to the intern, mentor and company modules; nothing here stays on
//! Django. The method and path pairs Django always failed on answer 405
//! (W3-ROL-1), the whole `bulk-assign/` collection included.
#![forbid(unsafe_code)]

pub mod access;
pub mod bulk;
pub mod grant;
pub mod holders;
pub mod list;
pub mod row;
pub mod system;
pub mod write;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{MethodRouter, get, patch, post};
use platform::Core;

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
            get(holders::bulk).patch(bulk::remove).post(grant::many::grant).put(holders::others),
        )
        .route(&format!("{R}/user-role/"), post(grant::single::grant).delete(grant::single::remove))
        .route(
            &format!("{R}/bulk-assign-excel/"),
            post(grant::excel::import).layer(DefaultBodyLimit::max(interns::sheet::BODY_LIMIT)),
        )
        .route(&format!("{R}/base-template/"), get(grant::excel::template))
        // Django routed every method here to a handler that always failed.
        .route(&format!("{R}/bulk-assign/"), MethodRouter::new())
        .merge(access::routes())
        .with_state(state)
}
