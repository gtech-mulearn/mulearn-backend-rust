//! The access editor (roles-as-data plan, steps 4, 8 and 9; the contract is
//! `docs/architecture/roles-editor-api.md`): who holds which role, what
//! each role grants, direct grants, and the audit trail with undo.
//!
//! | Route | Methods | Module |
//! |---|---|---|
//! | `me/access` | GET (the caller's permissions) | [`me`] |
//! | `dashboard/access/catalogue/` | GET | [`read`] |
//! | `dashboard/access/roles/` | GET, POST | [`read`], [`roles`] |
//! | `dashboard/access/roles/{id}/` | GET, PATCH, DELETE | [`read`], [`roles`] |
//! | `dashboard/access/roles/{id}/grants/` | PUT | [`grants`] |
//! | `dashboard/access/roles/{id}/grants/preview/` | POST | [`grants`] |
//! | `dashboard/access/roles/{id}/people/` | GET, POST | [`read`], [`links`] |
//! | `dashboard/access/roles/{id}/people/{link_id}/` | DELETE | [`links`] |
//! | `dashboard/access/people/{user_id}/` | GET | [`person`] |
//! | `dashboard/access/people/{user_id}/grants/` | POST | [`direct`] |
//! | `dashboard/access/people/{user_id}/grants/{id}/` | DELETE | [`direct`] |
//! | `dashboard/access/permissions/{name}/` | GET | [`person`] |
//! | `dashboard/access/check/` | GET | [`person`] |
//! | `dashboard/access/audit/` | GET | [`audit`] |
//! | `dashboard/access/audit/{id}/undo/` | POST | [`undo`] |
//!
//! Reads need `access.view`, writes `access.edit` (Admins). The editor
//! always shows the grant tables, whichever source decides checks
//! (`MULEARN_RS_ACCESS_SOURCE`): they are what the switch will make true.
//! Every write runs in one transaction with one `access_audit` row and
//! clears the caches it touched after the commit.

pub mod audit;
pub mod direct;
pub mod grants;
pub mod links;
pub mod me;
pub mod model;
pub mod person;
pub mod read;
pub mod roles;
pub mod rules;
pub mod state;
pub mod undo;

use axum::Router;
use axum::routing::{delete, get, post, put};

use crate::RolesState;

/// The editor's prefix.
const A: &str = "/api/v1/dashboard/access";

/// Every editor route, and `me/access`.
pub fn routes() -> Router<RolesState> {
    Router::new()
        .route("/api/v1/me/access", get(me::access))
        .route(&format!("{A}/catalogue/"), get(read::catalogue))
        .route(&format!("{A}/roles/"), get(read::roles).post(roles::create))
        .route(&format!("{A}/roles/{{id}}/"), get(read::role).patch(roles::update).delete(roles::delete))
        .route(&format!("{A}/roles/{{id}}/grants/"), put(grants::save))
        .route(&format!("{A}/roles/{{id}}/grants/preview/"), post(grants::preview))
        .route(&format!("{A}/roles/{{id}}/people/"), get(read::people).post(links::give))
        .route(&format!("{A}/roles/{{id}}/people/{{link_id}}/"), delete(links::take_back))
        .route(&format!("{A}/people/{{user_id}}/"), get(person::person))
        .route(&format!("{A}/people/{{user_id}}/grants/"), post(direct::give))
        .route(&format!("{A}/people/{{user_id}}/grants/{{id}}/"), delete(direct::take_back))
        .route(&format!("{A}/permissions/{{name}}/"), get(person::permission))
        .route(&format!("{A}/check/"), get(person::check))
        .route(&format!("{A}/audit/"), get(audit::list))
        .route(&format!("{A}/audit/{{id}}/undo/"), post(undo::undo))
}
