//! Profile routes (`/api/v1/dashboard/profile/...`).
//!
//! | Route | Methods | Login | Module |
//! |---|---|---|---|
//! | `""` | GET, PATCH | yes | [`account`] (DELETE: the `accounts` crate) |
//! | `user-profile/`, `user-profile/{muid}/` | GET | own / public | [`profile`] |
//! | `user-log/`, `user-log/{muid}/` | GET | own / public | [`activity`] |
//! | `get-user-levels/`, `get-user-levels/{muid}/` | GET | own / public | [`levels`] |
//! | `socials/`, `socials/{muid}/`, `socials/edit/` | GET, PUT | own / public | [`socials`] |
//! | `share-user-profile/` | PUT | yes | [`account`] |
//! | `share-user-profile/`, `share-user-profile/{uuid}/` | GET; GET, PUT | yes | [`share`] |
//! | `qrcode-get/{uuid}/` | GET | public | [`share`] |
//! | `rank/{muid}/`, `permute/{muid}/` | GET | public | [`card`] |
//! | `userterm-approved/{muid}/` | GET, POST | own | [`terms`] |
//! | `user-preferences/` | GET | yes | [`terms`] |
//! | `change-password/` | POST | yes | [`account`] |
//! | `ig-edit/` | GET, PATCH | yes | [`interests`] |
//! | `karma-feed/` | GET | public | [`feed`] |
//! | `user-level-feed/` | GET | yes | [`levels`] |
//! | `badges/{muid}` | GET | public | [`activity`] |
//! | `cover-pic/` | GET, POST, DELETE | yes | [`cover`] |
//!
//! A route with `{muid}` shows a public profile only; the same route without
//! it shows the caller's own and needs a login.
//!
//! The learner home (`/api/v1/dashboard/home/learner/{summary,streak}/`,
//! login) is here too: it shows the profile's rank ([`home`]).
#![forbid(unsafe_code)]

pub mod account;
pub mod activity;
pub mod card;
pub mod cover;
pub mod feed;
pub mod home;
pub mod interests;
pub mod karma;
pub mod levels;
pub mod profile;
pub mod share;
pub mod socials;
pub mod terms;
pub mod users;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post, put};
use bytes::Bytes;
use leaderboard::refresh::Boards;
use moka::future::Cache;
use platform::Core;

/// State of the profile routes.
#[derive(Clone)]
pub struct ProfileState {
    /// Shared dependencies.
    pub core: Core,
    /// Ranked snapshot shared with the leaderboard (rank, percentile).
    pub boards: Arc<Boards>,
    /// Levels and their tasks (60 s).
    pub catalogue: Cache<(), Arc<levels::Catalogue>>,
    /// Serialized karma feed per month (1 h).
    pub karma_feed: Cache<String, Bytes>,
}

platform::auth_from_core!(ProfileState);

impl ProfileState {
    /// State that reads ranks from `boards`.
    pub fn new(core: Core, boards: Arc<Boards>) -> Self {
        Self {
            core,
            boards,
            catalogue: Cache::builder().max_capacity(1).time_to_live(Duration::from_mins(1)).build(),
            karma_feed: Cache::builder().max_capacity(4).time_to_live(Duration::from_hours(1)).build(),
        }
    }
}

/// Every profile route, and the learner home.
pub fn router(state: ProfileState) -> Router {
    const P: &str = "/api/v1/dashboard/profile";
    const H: &str = "/api/v1/dashboard/home/learner";
    Router::new()
        .route(&format!("{H}/summary/"), get(home::summary::summary))
        .route(&format!("{H}/streak/"), get(home::streak::streak))
        .route(&format!("{P}/"), get(account::edit_get).patch(account::edit_patch))
        .route(&format!("{P}/user-profile/"), get(profile::own))
        .route(&format!("{P}/user-profile/{{muid}}/"), get(profile::public))
        .route(&format!("{P}/user-log/"), get(activity::own_log))
        .route(&format!("{P}/user-log/{{muid}}/"), get(activity::public_log))
        .route(&format!("{P}/get-user-levels/"), get(levels::own))
        .route(&format!("{P}/get-user-levels/{{muid}}/"), get(levels::public))
        .route(&format!("{P}/socials/"), get(socials::own))
        .route(&format!("{P}/socials/edit/"), put(socials::edit))
        .route(&format!("{P}/socials/{{muid}}/"), get(socials::public))
        .route(&format!("{P}/share-user-profile/"), get(share::own).put(account::share))
        .route(&format!("{P}/share-user-profile/{{uuid}}/"), get(share::qr).put(share::put))
        .route(&format!("{P}/qrcode-get/{{uuid}}/"), get(share::picture))
        .route(&format!("{P}/rank/{{muid}}/"), get(card::rank))
        .route(&format!("{P}/permute/{{muid}}/"), get(card::permute))
        .route(&format!("{P}/userterm-approved/{{muid}}/"), get(terms::status).post(terms::approve))
        .route(&format!("{P}/user-preferences/"), get(terms::preferences))
        .route(&format!("{P}/change-password/"), post(account::change_password))
        .route(&format!("{P}/ig-edit/"), get(interests::list).patch(interests::edit))
        .route(&format!("{P}/karma-feed/"), get(feed::karma_feed))
        .route(&format!("{P}/user-level-feed/"), get(levels::feed))
        .route(&format!("{P}/badges/{{muid}}"), get(activity::badges))
        .route(
            &format!("{P}/cover-pic/"),
            get(cover::get_cover)
                .post(cover::upload)
                .delete(cover::remove)
                .layer(DefaultBodyLimit::max(cover::BODY_LIMIT)),
        )
        .with_state(state)
}
