//! Karma vouchers (`api/dashboard/karma_voucher/`): claim tickets staff
//! issue for karma the Discord bot pays when the holder posts the code.
//!
//! | Route (`dashboard/karma-voucher/…`) | Methods | Django view |
//! |---|---|---|
//! | `''`, `create/` | GET (list); POST (create) | `VoucherLogAPI.get`, `.post` |
//! | `update/{id}/`, `delete/{id}/` | PATCH (edit); DELETE | `VoucherLogAPI.patch`, `.delete` |
//! | `import/` | POST | `ImportVoucherLogAPI` |
//! | `export/` | GET | `ExportVoucherLogAPI` |
//! | `base-template/` | GET | `VoucherBaseTemplateAPI` |
//!
//! Each route needs one `voucher.*` action (all Admins, Fellow, Associate). Django's
//! eight pairs that always failed (PATCH and DELETE on `''` and `create/`,
//! GET and POST on `update/{id}/` and `delete/{id}/`) are not routed: 405
//! (W5-KV-16).
//!
//! - Karma is 1 to 2,147,483,647 on every path, nobody issues a voucher to
//!   themselves, and every write leaves an audit row (W5-KV-1); [`form`],
//!   [`write`], [`import`].
//! - Codes are `P<ddmmyy><serial>`, allocated under one lock from the day's
//!   highest code, never reused (W5-KV-2); [`code`].
//! - The voucher mail is a job for the wave 5 worker, queued after the
//!   commit (W5-KV-4, W5-KV-17); [`mail`].
//! - No route awards karma: the bot pays a voucher when it is claimed.

#![forbid(unsafe_code)]

pub mod code;
pub mod export;
pub mod form;
pub mod import;
pub mod lookup;
pub mod mail;
pub mod openapi;
pub mod read;
pub mod rows;
pub mod store;
pub mod template;
pub mod write;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, patch, post};
use platform::Core;

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/karma-voucher";

/// State of the voucher routes.
#[derive(Clone)]
pub struct VouchersState {
    /// Shared dependencies.
    pub core: Core,
}

impl VouchersState {
    /// The state over `core`.
    pub fn new(core: Core) -> Self {
        Self { core }
    }
}

platform::auth_from_core!(VouchersState);

/// Every voucher route.
pub fn router(state: VouchersState) -> Router {
    let list_or_create = || get(read::list).post(write::create);
    let edit_or_delete = || patch(write::edit).delete(write::remove);
    Router::new()
        .route(&format!("{PREFIX}/"), list_or_create())
        .route(&format!("{PREFIX}/create/"), list_or_create())
        .route(&format!("{PREFIX}/update/{{id}}/"), edit_or_delete())
        .route(&format!("{PREFIX}/delete/{{id}}/"), edit_or_delete())
        .route(&format!("{PREFIX}/import/"), post(import::import).layer(DefaultBodyLimit::max(import::BODY_LIMIT)))
        .route(&format!("{PREFIX}/export/"), get(export::export))
        .route(&format!("{PREFIX}/base-template/"), get(template::download))
        .with_state(state)
}
