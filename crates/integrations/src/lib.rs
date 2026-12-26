//! Partner integrations (`api/integrations/`): KKEM's account links and
//! partner reads ([`kkem`]) and QSeverse's verifiable credentials
//! ([`qseverse`]).
//!
//! | Route (`integrations/…`) | Method | Django view | Who |
//! |---|---|---|---|
//! | `kkem/login/` | POST | `KKEMIntegrationLogin` | public, per-client limit shared with `auth/user-authentication/` |
//! | `kkem/authorization/` | POST | `KKEMAuthorizationAPI.post` | logged in, own account only, per-user limit |
//! | `kkem/authorization/{token}/` | every method 405 | `KKEMAuthorizationAPI` | none (W5-KKM-8, W5-KKM-9) |
//! | `kkem/user/status/{enc}/` | GET | `KKEMUserStatusAPI` | public, per-client limit |
//! | `kkem/user/{enc}/` | GET | `KKEMdetailsFetchAPI` | public, per-client limit |
//! | `kkem/users/` | GET | `KKEMBulkKarmaAPI` | partner key |
//! | `kkem/users/{muid}/` | GET | `KKEMIndividualKarmaAPI` | partner key |
//! | `kkem/hackathon-stats/` | GET | `HackathonStatsAPI` | partner key |
//! | `qseverse/issue-vc/` | POST | `IssueVerifiableCredentialView` | logged in |
//! | `qseverse/connected-users/` | GET | `GetAllConnectedUsersView` | `achievement.manage` |
//! | `qseverse/connected-users/search` | GET | `GetConnectedUserView` | logged in, own μID only |
//! | `qseverse/qs-credentials/` | GET | `GetQSCredentialsView` | `achievement.manage`, cached 5 min |
//!
//! Every partner call goes through `core.http` (5 s to connect, 30 s in
//! all). Wadhwani is retired (ADR 0020): its paths answer the JSON 404.

#![forbid(unsafe_code)]

pub mod kkem;
pub mod qseverse;

use std::time::Duration;

use axum::Router;
use axum::routing::{MethodRouter, get, post};
use moka::future::Cache;
use platform::Core;
use platform::throttle::{Limiter, Rate};
use serde_json::Value;

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/integrations";

/// How long QSeverse's credential templates are kept.
pub const CREDENTIALS_TTL: Duration = Duration::from_mins(5);

/// The routes' limits, each times `Settings::throttle_factor`.
#[derive(Clone, Debug)]
pub struct Limits {
    /// `kkem/login/`: the identity login's per-client limit, shared with
    /// `auth/user-authentication/` (W5-KKM-5).
    pub login: Limiter,
    /// The two link reads, per client: [`Limits::LINKS`] (W5-KKM-4, -7).
    pub links: Limiter,
    /// `kkem/authorization/`, per user: [`Limits::REQUESTS`] (W5-KKM-1).
    pub requests: Limiter,
}

impl Limits {
    /// The link reads' rate before the factor.
    pub const LINKS: Rate = Rate::per_minute(30);
    /// `kkem/authorization/`'s rate before the factor.
    pub const REQUESTS: Rate = Rate::per_hour(5);

    /// The limits times `factor`, `login` shared with the identity routes.
    #[must_use]
    pub fn new(login: Limiter, factor: u32) -> Self {
        Self {
            login,
            links: Limiter::new("kkem_link_read", Self::LINKS.times(factor)),
            requests: Limiter::new("kkem_link_request", Self::REQUESTS.times(factor)),
        }
    }
}

/// State of the integration routes.
#[derive(Clone)]
pub struct IntegrationsState {
    /// Shared dependencies.
    pub core: Core,
    /// The routes' limits.
    pub limits: Limits,
    /// QSeverse's credential templates, kept [`CREDENTIALS_TTL`].
    pub credentials: Cache<(), Value>,
}

platform::auth_from_core!(IntegrationsState);

impl IntegrationsState {
    /// The state over `core`; `login` is the identity login's limiter.
    pub fn new(core: Core, login: Limiter) -> Self {
        let limits = Limits::new(login, core.settings.throttle_factor);
        let credentials = Cache::builder().max_capacity(1).time_to_live(CREDENTIALS_TTL).build();
        Self { core, limits, credentials }
    }
}

/// Every integration route.
pub fn router(state: IntegrationsState) -> Router {
    let k = format!("{PREFIX}/kkem");
    let q = format!("{PREFIX}/qseverse");
    Router::new()
        .route(&format!("{k}/login/"), post(kkem::login::login))
        .route(&format!("{k}/authorization/"), post(kkem::authorization::request))
        .route(&format!("{k}/authorization/{{token}}/"), MethodRouter::new())
        .route(&format!("{k}/user/status/{{enc}}/"), get(kkem::reads::status))
        .route(&format!("{k}/user/{{enc}}/"), get(kkem::reads::details))
        .route(&format!("{k}/users/"), get(kkem::bulk::bulk))
        .route(&format!("{k}/users/{{muid}}/"), get(kkem::partner::individual))
        .route(&format!("{k}/hackathon-stats/"), get(kkem::partner::hackathon_stats))
        .route(&format!("{q}/issue-vc/"), post(qseverse::issue::issue))
        .route(&format!("{q}/connected-users/"), get(qseverse::reads::connected))
        .route(&format!("{q}/connected-users/search"), get(qseverse::reads::search))
        .route(&format!("{q}/qs-credentials/"), get(qseverse::reads::credentials))
        .with_state(state)
}
