//! Public site reads, and the media routes.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `app/version/` | GET | public | [`appver`] |
//! | `top100/leaderboard/` | GET | public | [`boards::programme`] |
//! | `dashboard/coupon/verify-coupon/` | POST | public, 10 a minute per client and per code | [`coupon`] |
//! | `public/beat-test-count/` | GET | public | [`beat`] |
//! | `public/campus-details/{college_code}/` | GET | public, 60 a minute per client | [`campus`] |
//! | `public/career-lab/ongoing/` | GET | public | [`careers`] |
//! | `public/career-lab/previous/` | GET | public | [`careers`] |
//! | `public/enablers/` | GET | public, 60 a minute per client | [`enablers`] |
//! | `public/external/user/` | GET | public, 100 a minute per client | [`external`] |
//! | `public/global-count/` | GET | public | [`counts`] |
//! | `public/gta-sandshore/` | GET | public | [`gta`] |
//! | `public/list-ig/` | GET | public | [`igs`] |
//! | `public/ig/list/` | GET | public | [`igs::list`] |
//! | `public/ig/{pk}/` | GET | public | [`igs::detail`] |
//! | `public/jobs/` | GET | public, a login adds eligibility | [`jobs`] |
//! | `dashboard/company/jobs/all/` | GET | the same list (Django mounted it twice) | [`jobs`] |
//! | `public/leaderboard/top-100/` | GET | public | [`boards::beken`] |
//! | `public/list-ig-top100/` | GET | public | [`boards::ig_top`] |
//! | `public/list/levels/` | GET | public | [`levels`] |
//! | `public/profile-pic/{muid}/` | GET | public | [`people`] |
//! | `media/uploads/`, `media/internal/...` | POST, GET | see [`media`] (only with the `MEDIA_*` settings) | [`media`] |
//! | `/muback-media/{*path}` | GET | public | [`media::file`] |
#![forbid(unsafe_code)]

pub mod appver;
pub mod beat;
pub mod boards;
pub mod campus;
pub mod careers;
pub mod counts;
pub mod coupon;
pub mod enablers;
pub mod external;
pub mod gta;
pub mod igs;
pub mod jobs;
pub mod levels;
pub mod media;
pub mod people;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::{get, post};
use bytes::Bytes;
use moka::future::Cache;
use platform::Core;
use platform::throttle::Limiter;
use profile::levels::Catalogue;

/// State of the site routes.
#[derive(Clone)]
pub struct SiteState {
    /// Shared dependencies.
    pub core: Core,
    /// The level catalogue, shared with the profile routes (60 s).
    pub catalogue: Cache<(), Arc<Catalogue>>,
    /// The global-count envelope (5 minutes).
    pub global_count: Cache<(), Bytes>,
    /// The public IG list envelope (10 minutes, as Django's).
    pub ig_list: Cache<(), Bytes>,
    /// The top-100 board envelope (5 minutes, as Django's).
    pub top100: Cache<(), Bytes>,
    /// IG top-100 envelopes by sorted group names (60 s; Django had none).
    pub ig_top100: Cache<Vec<String>, Bytes>,
    /// The TOP100 programme board envelope (10 minutes, as Django's).
    pub programme: Cache<(), Bytes>,
    /// The external user lookup's per-client limit.
    pub external: Limiter,
    /// The public campus page's per-client limit.
    pub campus: Limiter,
    /// The public enablers list's per-client limit.
    pub enablers: Limiter,
    /// The GTA Sandshore counts (5 minutes, last good answer kept).
    pub gta: gta::Feed,
    /// The coupon check's limits.
    pub coupon: coupon::Limits,
}

platform::auth_from_core!(SiteState);

impl SiteState {
    /// State sharing the profile routes' level catalogue.
    pub fn new(core: Core, catalogue: Cache<(), Arc<Catalogue>>) -> Self {
        let gta = gta::Feed::new(&core.settings.gta_rank_url, core.http.clone(), gta::FRESH, gta::RETRY);
        let factor = core.settings.throttle_factor;
        Self {
            core,
            catalogue,
            global_count: Cache::builder().max_capacity(1).time_to_live(Duration::from_mins(5)).build(),
            ig_list: Cache::builder().max_capacity(1).time_to_live(Duration::from_mins(10)).build(),
            top100: Cache::builder().max_capacity(1).time_to_live(Duration::from_mins(5)).build(),
            ig_top100: Cache::builder().max_capacity(256).time_to_live(Duration::from_mins(1)).build(),
            programme: Cache::builder().max_capacity(1).time_to_live(Duration::from_mins(10)).build(),
            external: external::limiter(factor),
            campus: campus::limiter(factor),
            enablers: enablers::limiter(factor),
            gta,
            coupon: coupon::Limits::new(factor),
        }
    }
}

pub use groups::card::json_text;

/// Every site route.
pub fn router(state: SiteState) -> Router {
    const P: &str = "/api/v1/public";
    Router::new()
        .route("/api/v1/app/version/", get(appver::version))
        .route("/api/v1/top100/leaderboard/", get(boards::programme::leaderboard))
        .route("/api/v1/dashboard/coupon/verify-coupon/", post(coupon::verify))
        .route("/api/v1/dashboard/company/jobs/all/", get(jobs::list))
        .route(&format!("{P}/beat-test-count/"), get(beat::count))
        .route(&format!("{P}/campus-details/{{college_code}}/"), get(campus::details))
        .route(&format!("{P}/career-lab/ongoing/"), get(careers::ongoing))
        .route(&format!("{P}/career-lab/previous/"), get(careers::previous))
        .route(&format!("{P}/enablers/"), get(enablers::list))
        .route(&format!("{P}/external/user/"), get(external::user))
        .route(&format!("{P}/global-count/"), get(counts::global))
        .route(&format!("{P}/gta-sandshore/"), get(gta::sandshore))
        .route(&format!("{P}/list-ig/"), get(igs::list_names))
        .route(&format!("{P}/ig/list/"), get(igs::list::list))
        .route(&format!("{P}/ig/{{pk}}/"), get(igs::detail::detail))
        .route(&format!("{P}/jobs/"), get(jobs::list))
        .route(&format!("{P}/leaderboard/top-100/"), get(boards::beken::top100))
        .route(&format!("{P}/list-ig-top100/"), get(boards::ig_top::list))
        .route(&format!("{P}/list/levels/"), get(levels::list))
        .route(&format!("{P}/profile-pic/{{muid}}/"), get(people::profile_pic))
        .merge(media::routes(state.core.media_worker.is_some()))
        .with_state(state)
}
