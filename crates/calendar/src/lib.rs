//! Calendars: the seven public calendars and the dashboard calendar.
//!
//! | Route | Methods | Access | Module |
//! |---|---|---|---|
//! | `calendar/ig-mentor/{id}/sessions/` | GET | public, a login shows meeting links | [`sessions`] |
//! | `calendar/campus-mentor/{id}/sessions/` | GET | same | [`sessions`] |
//! | `calendar/company/{id}/sessions/` | GET | same | [`sessions`] |
//! | `calendar/events/` | GET | public, a login widens what is shown | [`events`] |
//! | `calendar/ig/{id}/events/` | GET | same | [`events`] |
//! | `calendar/campus/{id}/events/` | GET | same | [`events`] |
//! | `calendar/company/{id}/events/` | GET | same | [`events`] |
//! | `dashboard/calendar/events/` | GET | public; a refused token is 403/1000 | [`dashboard`] |
//!
//! Every calendar puts sessions in buckets by one rule ([`buckets`]) and
//! shows events by the one visibility rule ([`::events::visibility`]).
#![forbid(unsafe_code)]

/// The public handlers of one entity calendar: each reads the client, the
/// optional login, the id and the query, and calls the module's `calendar`
/// with its entity. Written once here, used by [`events`] and [`sessions`].
macro_rules! entity_handlers {
    ($($(#[$doc:meta])* $name:ident => $entity:expr;)*) => {$(
        $(#[$doc])*
        pub async fn $name(
            State(st): State<CalendarState>,
            ClientIp(ip): ClientIp,
            MaybeUser(user): MaybeUser,
            Path(id): Path<String>,
            RawQuery(raw): RawQuery,
        ) -> ApiResult<Response> {
            calendar(&st, $entity, &ip.to_string(), user.as_ref(), &id, raw.as_deref()).await
        }
    )*};
}

pub mod buckets;
pub mod dashboard;
pub mod events;
pub mod sessions;
pub mod window;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use bytes::Bytes;
use moka::future::Cache;
use platform::Core;
use platform::envelope::ApiError;
use platform::throttle::{Limiter, Rate};
use sqlx::MySqlPool;

/// How long a public calendar answer is reused (ADR 0025).
pub const FRESH: Duration = Duration::from_mins(1);
/// Most bytes each calendar cache holds. Entries are weighed by size: the
/// database folds accents, so `scope=glóbal` and its like each cache a full
/// answer under a new key.
pub const CACHE_BYTES: u64 = 64 * 1024 * 1024;
/// Calls a minute one client may make to the public calendars, together.
pub const PER_MINUTE: u32 = 60;

/// State of the calendar routes.
#[derive(Clone)]
pub struct CalendarState {
    /// Shared dependencies.
    pub core: Core,
    /// Session lists per calendar, month and status (`None`: no such IG or
    /// organisation). Buckets and meeting links are decided per request.
    pub sessions: Cache<sessions::Key, Option<Arc<[sessions::Session]>>>,
    /// Anonymous event calendar answers.
    pub events: Cache<events::Key, Option<Bytes>>,
    /// The public calendars' shared per-client limit.
    pub limiter: Limiter,
}

impl CalendarState {
    /// Empty caches.
    pub fn new(core: Core) -> Self {
        let rate = Rate::per_minute(PER_MINUTE).times(core.settings.throttle_factor);
        Self {
            core,
            sessions: Cache::builder()
                .max_capacity(CACHE_BYTES)
                .weigher(|_, v: &Option<Arc<[sessions::Session]>>| {
                    v.as_deref().map_or(64, |list| list.iter().map(sessions::Session::weight).sum::<u32>().max(64))
                })
                .time_to_live(FRESH)
                .build(),
            events: Cache::builder()
                .max_capacity(CACHE_BYTES)
                .weigher(|_, v: &Option<Bytes>| v.as_ref().map_or(64, |b| u32::try_from(b.len()).unwrap_or(u32::MAX)))
                .time_to_live(FRESH)
                .build(),
            limiter: Limiter::new("public_calendar", rate),
        }
    }
}

platform::auth_from_core!(CalendarState);

/// What a calendar belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Entity {
    /// An interest group.
    Ig,
    /// An organisation of type `College`.
    College,
    /// An organisation of type `Company`.
    Company,
}

impl Entity {
    /// The stored id of the IG or organisation with this id, if there is one.
    pub async fn find(self, pool: &MySqlPool, id: &str) -> Result<Option<String>, ApiError> {
        let sql = match self {
            Self::Ig => "SELECT id FROM interest_group WHERE id = ? LIMIT 1",
            Self::College => "SELECT id FROM organization WHERE id = ? AND org_type = 'College' LIMIT 1",
            Self::Company => "SELECT id FROM organization WHERE id = ? AND org_type = 'Company' LIMIT 1",
        };
        Ok(sqlx::query_scalar(sql).bind(id).fetch_optional(pool).await?)
    }

    /// `mentorship_session.session_type` of its sessions.
    pub fn session_type(self) -> &'static str {
        match self {
            Self::Ig => "ig_session",
            Self::College => "campus_session",
            Self::Company => "company_session",
        }
    }

    /// The session calendar's 400 text for an unknown id.
    pub fn session_missing(self) -> &'static str {
        match self {
            Self::Ig => "Interest Group not found",
            Self::College => "Campus not found",
            Self::Company => "Company org not found",
        }
    }

    /// The event calendar's 400 text for an unknown id.
    pub fn event_missing(self) -> &'static str {
        match self {
            Self::Company => "Company not found",
            other => other.session_missing(),
        }
    }

    /// The `month` of this entity's calendar ([`window::public_month`]).
    /// Django looked the calendar up before reading the month, so a month
    /// that cannot be read on an unknown id is the `missing` 400.
    pub async fn month(
        self,
        pool: &MySqlPool,
        id: &str,
        raw: Option<&str>,
        missing: &'static str,
    ) -> Result<Option<window::Month>, ApiError> {
        match window::public_month(raw) {
            Ok(month) => Ok(month),
            Err(bad) => Err(match self.find(pool, id).await? {
                Some(_) => bad,
                None => ApiError::bad(missing),
            }),
        }
    }
}

/// Every calendar route.
pub fn router(state: CalendarState) -> Router {
    const C: &str = "/api/v1/calendar";
    Router::new()
        .route(&format!("{C}/ig-mentor/{{id}}/sessions/"), get(sessions::ig))
        .route(&format!("{C}/campus-mentor/{{id}}/sessions/"), get(sessions::campus))
        .route(&format!("{C}/company/{{id}}/sessions/"), get(sessions::company))
        .route(&format!("{C}/events/"), get(events::all))
        .route(&format!("{C}/ig/{{id}}/events/"), get(events::ig))
        .route(&format!("{C}/campus/{{id}}/events/"), get(events::campus))
        .route(&format!("{C}/company/{{id}}/events/"), get(events::company))
        .route("/api/v1/dashboard/calendar/events/", get(dashboard::calendar))
        .with_state(state)
}
