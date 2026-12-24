//! User routes under `dashboard/user/` (wave 2): the caller's own account
//! data, the user directory, admin user management, and role and
//! organisation verification. The password-reset trio of the same prefix
//! lives in `identity`.
//!
//! | Route (`dashboard/user/…`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `info/` | GET | login | [`info`] |
//! | `preferences/` | GET, PATCH | login | [`preferences`] |
//! | `organization/`, `organization/list/` | GET, POST | login | [`org_link`] |
//! | `profile/update/` | POST, PATCH | login | [`picture`] |
//! | `search/` | GET | anyone | [`search`] |
//! | `unverified-org-links/`, `unverified-org-links/{link_id}/` | GET, PATCH | `org_link.verify` | [`org_verify`] |
//! | `verification/`, `verification/csv/`, `verification/{link_id}/` | GET, GET, PATCH and DELETE | `role.verify` | [`verification`] |
//! | `""`, `csv/`, `{user_id}/` | GET, GET, GET, PATCH and DELETE | `user.manage` | [`admin`] |
#![forbid(unsafe_code)]

pub mod admin;
pub mod alumni;
pub mod erase;
pub mod export;
pub mod info;
pub mod intern;
pub mod org_link;
pub mod org_verify;
pub mod picture;
pub mod preferences;
pub mod search;
pub mod verification;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::get;
use platform::Core;
use platform::throttle::Limiter;

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/user";

/// State of the user routes.
#[derive(Clone)]
pub struct UsersState {
    /// Shared dependencies.
    pub core: Core,
    /// Anonymous user searches per client.
    pub search: Limiter,
}

platform::auth_from_core!(UsersState);

impl UsersState {
    /// Fresh state.
    pub fn new(core: Core) -> Self {
        let search = search::limiter(core.settings.throttle_factor);
        Self { core, search }
    }
}

/// Every user route.
pub fn router(state: UsersState) -> Router {
    let p = PREFIX;
    Router::new()
        .route(&format!("{p}/"), get(admin::list))
        .route(&format!("{p}/csv/"), get(admin::csv))
        .route(
            &format!("{p}/{{user_id}}/"),
            get(admin::detail::read).patch(admin::edit::patch).delete(admin::remove::delete),
        )
        .route(&format!("{p}/info/"), get(info::info))
        .route(&format!("{p}/preferences/"), get(preferences::read).patch(preferences::update))
        .route(&format!("{p}/organization/"), get(org_link::college).post(org_link::link))
        .route(&format!("{p}/organization/list/"), get(org_link::college).post(org_link::link))
        .route(
            &format!("{p}/profile/update/"),
            axum::routing::post(picture::upload)
                .patch(picture::discord_sync)
                .layer(DefaultBodyLimit::max(picture::BODY_LIMIT)),
        )
        .route(&format!("{p}/search/"), get(search::search))
        .route(&format!("{p}/unverified-org-links/"), get(org_verify::list))
        .route(&format!("{p}/unverified-org-links/{{link_id}}/"), axum::routing::patch(org_verify::set))
        .route(&format!("{p}/verification/"), get(verification::list))
        .route(&format!("{p}/verification/csv/"), get(verification::csv))
        .route(
            &format!("{p}/verification/{{link_id}}/"),
            axum::routing::patch(verification::write::patch).delete(verification::write::delete),
        )
        .with_state(state)
}
