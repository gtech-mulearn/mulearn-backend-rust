//! Notifications: the learner feed and the team's announcement tools
//! (wave 2).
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
//! | `notification/activity-log/` | GET | team | [`team::activity`] |
//! | `notification/admin/broadcast/` | POST | team | [`team::send`] |
//! | `notification/broadcast/list/all/` | GET | team | [`team::list`] |
//! | `notification/broadcast/create/` | POST | team | [`team::write`] |
//! | `notification/broadcast/update/id/{id}/` | PATCH | team | [`team::write`] |
//! | `notification/broadcast/delete/id/{id}/` | DELETE | team | [`team::delete`] |
//! | `notification/broadcast/delete/all/` | DELETE | team | [`team::delete`] |
//!
//! The feed merges a user's own `notification` rows with the
//! `broadcast_notification` rows their memberships reach ([`audience`]).
//! A broadcast row is shared, so a user's read and archive state for it
//! lives in their own `broadcast_notification_read` receipt.
//!
//! "team" is a verified Admin or a holder of the Push Notifications
//! capability ([`team`]).
#![forbid(unsafe_code)]

pub mod audience;
pub mod feed;
pub mod ids;
pub mod links;
pub mod paging;
pub mod team;

use axum::Router;
use axum::routing::{delete, get, patch, post};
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
    use team::{activity, delete as remove, list as team_list, send, write};
    Router::new()
        .route("/api/v1/notification/", get(list::list))
        .route("/api/v1/notification/unread-count/", get(badge::unread_count))
        .route("/api/v1/notification/read-all/", patch(receipts::read_all))
        .route("/api/v1/notification/read/", patch(receipts::read_many))
        .route("/api/v1/notification/delete/all/", delete(receipts::delete_all))
        .route("/api/v1/notification/{id}/read/", patch(receipts::read_one))
        .route("/api/v1/notification/{id}/archive/", patch(receipts::archive))
        .route("/api/v1/notification/{id}/", delete(receipts::delete_one))
        .route("/api/v1/notification/activity-log/", get(activity::activity_log))
        .route("/api/v1/notification/admin/broadcast/", post(send::send))
        .route("/api/v1/notification/broadcast/list/all/", get(team_list::list))
        .route("/api/v1/notification/broadcast/create/", post(write::create))
        .route("/api/v1/notification/broadcast/update/id/{id}/", patch(write::update))
        .route("/api/v1/notification/broadcast/delete/id/{id}/", delete(remove::delete_one))
        .route("/api/v1/notification/broadcast/delete/all/", delete(remove::delete_all))
        .with_state(state)
}
