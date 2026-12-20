//! Notifications: the learner feed (wave 2).
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `notification/` | GET | login | [`feed::list`] |
//! | `notification/unread-count/` | GET | login | [`feed::badge`] |
//! | `notification/read-all/` | PATCH | login | [`feed::receipts`] |
//! | `notification/read/` | PATCH | login | [`feed::receipts`] |
//! | `notification/{id}/read/` | PATCH | login | [`feed::receipts`] |
//! | `notification/{id}/archive/` | PATCH | login | [`feed::receipts`] |
//! | `notification/{id}/` | DELETE | login | [`feed::receipts`] |
//! | `notification/delete/all/` | DELETE | login | [`feed::receipts`] |
//!
//! The feed merges a user's own `notification` rows with the
//! `broadcast_notification` rows their memberships reach ([`audience`]).
//! A broadcast row is shared, so a user's read and archive state for it
//! lives in their own `broadcast_notification_read` receipt.
#![forbid(unsafe_code)]

pub mod audience;
pub mod feed;
pub mod ids;

use axum::Router;
use axum::routing::{delete, get, patch};
use platform::Core;

/// State of the notification routes.
#[derive(Clone)]
pub struct NotifyState {
    /// Shared dependencies.
    pub core: Core,
}

platform::auth_from_core!(NotifyState);

/// Every notification route.
pub fn router(state: NotifyState) -> Router {
    use feed::{badge, list, receipts};
    Router::new()
        .route("/api/v1/notification/", get(list::list))
        .route("/api/v1/notification/unread-count/", get(badge::unread_count))
        .route("/api/v1/notification/read-all/", patch(receipts::read_all))
        .route("/api/v1/notification/read/", patch(receipts::read_many))
        .route("/api/v1/notification/delete/all/", delete(receipts::delete_all))
        .route("/api/v1/notification/{id}/read/", patch(receipts::read_one))
        .route("/api/v1/notification/{id}/archive/", patch(receipts::archive))
        .route("/api/v1/notification/{id}/", delete(receipts::delete_one))
        .with_state(state)
}
