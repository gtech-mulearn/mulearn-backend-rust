//! μLearn short links (Django `api/url_shortener/`): staff create, list,
//! edit and delete the links `mulearn.org/r/<short_url>` resolves, and
//! read each link's click analytics.
//!
//! | Path (under `/api/v1/url-shortener/`) | Methods | Access | Module |
//! |---|---|---|---|
//! | `list/`, `create/` | GET | `short_link.manage` | [`list`] (`UrlShortenerAPI.get`) |
//! | `create/`, `list/` | POST | `short_link.manage` | [`write`] (`UrlShortenerAPI.post`) |
//! | `edit/{url_id}/`, `delete/{url_id}/` | PUT | `short_link.manage` | [`write`] (`UrlShortenerAPI.put`) |
//! | `delete/{url_id}/`, `edit/{url_id}/` | DELETE | `short_link.manage` | [`write`] (`UrlShortenerAPI.delete`) |
//! | `get-analytics/{url_id}/` | GET | `short_link.manage` | [`analytics`] (`UrlAnalyticsAPI`) |
//!
//! Django mounts one view on four paths; the method and path pairs it
//! always answered 500 on (PUT and DELETE on `create/` and `list/`, GET and
//! POST on `edit/{url_id}/` and `delete/{url_id}/`) are not registered and
//! answer 405 (W5-URL-3). Nothing here follows a link or records a click:
//! the redirect service outside this backend writes `url_shortener_tracker`.
#![forbid(unsafe_code)]

pub mod analytics;
pub mod form;
pub mod list;
pub mod write;

use axum::Router;
use axum::routing::{get, put};
use platform::Core;

/// What the link routes share.
#[derive(Clone)]
pub struct LinksState {
    /// Shared dependencies.
    pub core: Core,
}

platform::auth_from_core!(LinksState);

/// The URL shortener prefix.
pub const PREFIX: &str = "/api/v1/url-shortener";

/// Every link route.
pub fn router(state: LinksState) -> Router {
    let mut r = Router::new();
    for base in ["create/", "list/"] {
        r = r.route(&format!("{PREFIX}/{base}"), get(list::list).post(write::create));
    }
    for verb in ["edit", "delete"] {
        r = r.route(&format!("{PREFIX}/{verb}/{{url_id}}/"), put(write::update).delete(write::delete));
    }
    r.route(&format!("{PREFIX}/get-analytics/{{url_id}}/"), get(analytics::analytics)).with_state(state)
}
