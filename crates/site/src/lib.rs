//! Public site reads.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `app/version/` | GET | public | [`appver`] |
//! | `public/global-count/` | GET | public | [`counts`] |
//! | `public/list-ig/` | GET | public | [`igs`] |
//! | `public/ig/list/` | GET | public | [`igs::list`] |
//! | `public/ig/{pk}/` | GET | public | [`igs::detail`] |
//! | `public/jobs/` | GET | public, a login adds eligibility | [`jobs`] |
//! | `public/list/levels/` | GET | public | [`levels`] |
//! | `public/profile-pic/{muid}/` | GET | public | [`people`] |
#![forbid(unsafe_code)]

pub mod appver;
pub mod counts;
pub mod igs;
pub mod jobs;
pub mod levels;
pub mod people;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::FromRef;
use axum::routing::get;
use bytes::Bytes;
use moka::future::Cache;
use platform::Core;
use profile::levels::Catalogue;
use serde_json::Value;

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
}

impl FromRef<SiteState> for platform::auth::AuthService {
    fn from_ref(s: &SiteState) -> Self {
        s.core.auth.clone()
    }
}

impl SiteState {
    /// State sharing the profile routes' level catalogue.
    pub fn new(core: Core, catalogue: Cache<(), Arc<Catalogue>>) -> Self {
        Self {
            core,
            catalogue,
            global_count: Cache::builder().max_capacity(1).time_to_live(Duration::from_mins(5)).build(),
            ig_list: Cache::builder().max_capacity(1).time_to_live(Duration::from_mins(10)).build(),
        }
    }
}

/// A JSON text column as Django's serializer leaves it: `null`, `""`, the
/// parsed value, or the raw text when it is not JSON.
///
/// ```
/// use site::json_text;
/// assert_eq!(json_text(Some("[1]")), serde_json::json!([1]));
/// assert_eq!(json_text(Some("plain")), serde_json::json!("plain"));
/// assert_eq!(json_text(Some("")), serde_json::json!(""));
/// assert_eq!(json_text(None), serde_json::Value::Null);
/// ```
pub fn json_text(raw: Option<&str>) -> Value {
    match raw {
        None => Value::Null,
        Some(t) => serde_json::from_str(t).unwrap_or_else(|_| Value::from(t)),
    }
}

/// Every site route.
pub fn router(state: SiteState) -> Router {
    const P: &str = "/api/v1/public";
    Router::new()
        .route("/api/v1/app/version/", get(appver::version))
        .route(&format!("{P}/global-count/"), get(counts::global))
        .route(&format!("{P}/list-ig/"), get(igs::list_names))
        .route(&format!("{P}/ig/list/"), get(igs::list::list))
        .route(&format!("{P}/ig/{{pk}}/"), get(igs::detail::detail))
        .route(&format!("{P}/jobs/"), get(jobs::list))
        .route(&format!("{P}/list/levels/"), get(levels::list))
        .route(&format!("{P}/profile-pic/{{muid}}/"), get(people::profile_pic))
        .with_state(state)
}
