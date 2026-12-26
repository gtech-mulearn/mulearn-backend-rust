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
//! | `push/devices/` | POST, DELETE | login | [`push::devices`] |
//! | `push/opened/` | POST | login | [`push::devices`] |
//! | `push/preferences/` | GET, PATCH | login | [`push::prefs`] |
//! | `push/admin/config/` | GET, PATCH | team; PATCH Admin | [`push::config`] |
//! | `push/admin/campaigns/` | GET, POST | team | [`push::campaigns`] |
//! | `push/admin/campaigns/{id}/` | GET | team | [`push::campaigns`] |
//! | `push/admin/campaigns/{id}/{action}/` | POST | team | [`push::campaigns`] |
//! | `push/admin/stats/` | GET | team | [`push::stats`] |
//! | `push/admin/audience-options/` | GET | team | [`push::options`] |
//! | `push/admin/test/` | POST | team | [`push::test_push`] |
//!
//! The feed merges a user's own `notification` rows with the
//! `broadcast_notification` rows their memberships reach ([`audience`]).
//! A broadcast row is shared, so a user's read and archive state for it
//! lives in their own `broadcast_notification_read` receipt.
//!
//! "team" is a verified Admin or a holder of the Push Notifications
//! capability ([`team`]).
//!
//! Other crates write notifications through [`write`](mod@write) (Django's plain
//! rows) and [`dispatch`] (its typed `NotificationService.dispatch`).
#![forbid(unsafe_code)]

pub mod audience;
pub mod dispatch;
pub mod feed;
pub mod ids;
pub mod links;
pub mod paging;
pub mod push;
pub mod team;
pub mod write;

use axum::Router;
use axum::routing::{delete, get, patch, post};
use platform::Core;
use platform::throttle::Limiter;

/// State of the notification routes.
#[derive(Clone)]
pub struct NotifyState {
    /// Shared dependencies.
    pub core: Core,
    /// Device registrations per account (W2-NTF-22).
    pub device_registrations: Limiter,
    /// Push stats answers per `days` (W2-NTF-16).
    pub push_stats: push::stats::StatsCache,
    /// FCM, for test pushes.
    pub fcm: std::sync::Arc<platform::fcm::Fcm>,
}

impl NotifyState {
    /// Fresh limits and caches.
    pub fn new(core: Core) -> Self {
        let rate = push::devices::REGISTER_RATE.times(core.settings.throttle_factor);
        let fcm = std::sync::Arc::new(platform::fcm::Fcm::new(&core.settings, core.http.clone()));
        Self {
            core,
            device_registrations: Limiter::new("push_device_register", rate),
            push_stats: push::stats::cache(),
            fcm,
        }
    }
}

platform::auth_from_core!(NotifyState);

/// Every notification route.
pub fn router(state: NotifyState) -> Router {
    use feed::{badge, list, receipts};
    use push::{campaigns, config, devices, options, prefs, stats, test_push};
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
        .route("/api/v1/push/devices/", post(devices::register).delete(devices::unregister))
        .route("/api/v1/push/opened/", post(devices::opened))
        .route("/api/v1/push/preferences/", get(prefs::get_prefs).patch(prefs::patch_prefs))
        .route("/api/v1/push/admin/config/", get(config::get_config).patch(config::patch_config))
        .route("/api/v1/push/admin/campaigns/", get(campaigns::list).post(campaigns::create))
        .route("/api/v1/push/admin/campaigns/{id}/", get(campaigns::detail))
        .route("/api/v1/push/admin/campaigns/{id}/{action}/", post(campaigns::action))
        .route("/api/v1/push/admin/stats/", get(stats::stats))
        .route("/api/v1/push/admin/audience-options/", get(options::audience_options))
        .route("/api/v1/push/admin/test/", post(test_push::send))
        .with_state(state)
}
