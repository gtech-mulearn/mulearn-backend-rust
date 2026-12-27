//! Runtime configuration from environment variables.
//!
//! The Rust API reads the same variable names as the Django settings
//! (`DATABASE_*`, `SECRET_KEY`, `BE_DOMAIN_NAME`, `AUTH_DOMAIN`, ...), so one
//! `.env` drives both processes during the cutover. Rust-only knobs use the
//! `MULEARN_RS_` prefix. Secrets are wrapped so they never reach logs.
//! The worker binary's own settings are in [`worker`].

pub mod outbound;
pub mod worker;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};

#[path = "config_media.rs"]
mod media;
pub use self::outbound::{DiscordBot, Smtp};
pub use media::{MediaSettings, worker_url_ok};

/// A value that must not be printed.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    /// Wraps a secret value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The secret value. Call only where it is used.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Whether `given` is the secret, compared in constant time: the
    /// SHA-256 digests of both are compared, so the time taken says nothing
    /// of either value or length.
    ///
    /// ```
    /// let s = platform::config::Secret::new("k-1");
    /// assert!(s.matches("k-1"));
    /// assert!(!s.matches("k-2") && !s.matches("k-1 ") && !s.matches(""));
    /// ```
    pub fn matches(&self, given: &str) -> bool {
        use sha2::{Digest, Sha256};
        use subtle::ConstantTimeEq;
        Sha256::digest(self.0.as_bytes()).ct_eq(&Sha256::digest(given.as_bytes())).into()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Everything the server needs at startup.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Listen address (`MULEARN_RS_BIND`, default `127.0.0.1:8200`).
    pub bind: SocketAddr,
    /// MySQL host.
    pub db_host: String,
    /// MySQL port.
    pub db_port: u16,
    /// MySQL user.
    pub db_user: String,
    /// MySQL password.
    pub db_password: Secret,
    /// MySQL database.
    pub db_name: String,
    /// Pool size (`MULEARN_RS_DB_MAX_CONNECTIONS`, default 32).
    pub db_max_connections: u32,
    /// Server-side limit for one SELECT (`MULEARN_RS_DB_STATEMENT_TIMEOUT_MS`, default 10000).
    pub db_statement_timeout_ms: u64,
    /// HS256 key shared with the authserver.
    pub secret_key: Secret,
    /// Public origin of this API, prefixed to media URLs.
    pub be_domain_name: String,
    /// Base of media-asset image links, `<base>/v1/media/<media_id>`
    /// (`MEDIA_PUBLIC_BASE_URL`, Django's setting of the same name; default empty).
    pub media_public_base_url: String,
    /// The media worker (all five `MEDIA_*` settings); `None` when none is set.
    pub media: Option<MediaSettings>,
    /// Whether the worker's media cleanup only logs what it would do
    /// (`MEDIA_CLEANUP_DRY_RUN`, Django's setting, default true). Only
    /// `mulearn-worker` reads it.
    pub media_cleanup_dry_run: bool,
    /// Public origin of the dashboard.
    pub fr_domain_name: String,
    /// Authserver origin for the login proxies.
    pub auth_domain: String,
    /// The key of the authserver's internal routes (`PROTECTED_API_KEY`),
    /// which signup needs for a Google account. Unset, those signups fail.
    pub protected_api_key: Option<Secret>,
    /// The key partners send as `protectionKey` to the organisation lists
    /// under `protected/organisation/` (`ORG_PARTNER_API_KEY`, Rust only;
    /// never `PROTECTED_API_KEY`). Unset, those lists refuse every caller.
    pub org_partner_api_key: Option<Secret>,
    /// The key services send as `Api-Key` to the backend's service routes
    /// (`BACKEND_API_KEY`, Django's setting). Unset, those routes refuse
    /// every caller.
    pub backend_api_key: Option<Secret>,
    /// Directory that holds `user/profile/<id>.png` and `user/cover/<id>.png`.
    pub media_root: PathBuf,
    /// Django's log folder (`LOGGER_DIR_PATH`), read by the error log
    /// viewer. Unset or empty: no folder, every log file is missing.
    pub logger_dir: Option<PathBuf>,
    /// Discord webhook for profile change events (none: events are dropped and counted).
    pub discord_webhook: Option<Secret>,
    /// Redis URL of Django's cache (database 1), used only to keep Django's
    /// cached IG lists coherent after Rust writes IG links.
    pub django_cache_redis: Option<String>,
    /// Redis URL of the Celery broker (database 2, Django's `CELERY_BROKER_URL`),
    /// for work Rust hands to Django's workers ([`crate::celery`]).
    pub celery_broker_redis: Option<String>,
    /// How often ranked leaderboard snapshots are rebuilt (`MULEARN_RS_BOARD_REFRESH_SECS`, default 60).
    pub board_refresh: Duration,
    /// Per-request deadline (`MULEARN_RS_REQUEST_TIMEOUT_SECS`, default 30).
    pub request_timeout: Duration,
    /// Proxies in front of the API that append to `X-Forwarded-For`
    /// (`MULEARN_RS_TRUSTED_PROXIES`, default 1: nginx). See [`crate::client_ip`].
    pub trusted_proxies: usize,
    /// Multiplies every per-client rate limit (`MULEARN_RS_THROTTLE_FACTOR`, default 1). Load
    /// tests send everything from one address and raise it; production leaves it at 1.
    pub throttle_factor: u32,
    /// Which table decides permissions (`MULEARN_RS_ACCESS_SOURCE`: code, shadow or grants; with
    /// grants, `MULEARN_RS_ACCESS_GRANT_AREAS` may list the areas switched): roles-as-data plan,
    /// steps 5 and 6.
    pub access: crate::permission::AccessConfig,
    /// Whether `GET /api/v1/openapi.json` serves the API description (`MULEARN_RS_OPENAPI`,
    /// Rust only, default false): it lists every route, so it is turned on where wanted.
    pub serve_openapi: bool,
    /// The college counts behind `public/gta-sandshore/`
    /// (`MULEARN_RS_GTA_RANK_URL`, default Django's fixed URL).
    pub gta_rank_url: String,
    /// Django's `fcm.is_configured()`: `PUSH_ENABLED` (default true) and a
    /// non-empty `FIREBASE_CREDENTIALS`. Only whether the credentials are set
    /// is kept, never their value.
    pub push_configured: bool,
    /// `FIREBASE_CREDENTIALS` itself (the service-account JSON or its path),
    /// read by [`crate::fcm`] on the first send only, never logged.
    pub firebase_credentials: Option<Secret>,
    /// FCM's origin (`MULEARN_RS_FCM_BASE_URL`, default
    /// `https://fcm.googleapis.com`; tests name a local fake).
    pub fcm_base_url: String,
    /// The credential issuer (`QSEVERSE_BASE_URL`): `issue-vc` keeps only
    /// links on its host. Unset, no link is kept.
    pub qseverse_base_url: Option<String>,
    /// QSeverse's API key (`QSEVERSE_API_KEY`). Unset, every QSeverse call fails.
    pub qseverse_api_key: Option<Secret>,
    /// Django's `SYSTEM_ADMIN_ID`: the system account, which is never
    /// deleted. Unset, no account is protected by id.
    pub system_admin_id: Option<String>,
    /// The Discord OAuth app that connect-discord signs in with, when both
    /// `DISCORD_CLIENT_ID` and `DISCORD_CLIENT_SECRET` are set.
    pub discord_app: Option<DiscordApp>,
    /// Discord's API root (`MULEARN_RS_DISCORD_API`), where the OAuth code
    /// is exchanged.
    pub discord_api: String,
    /// The Razorpay key id and secret donations are paid with (Django's `RAZORPAY_ID` and
    /// `RAZORPAY_SECRET`), when both are set. Unset, every Razorpay call fails.
    pub razorpay: Option<(String, Secret)>,
    /// Razorpay's API origin (`MULEARN_RS_RAZORPAY_BASE_URL`, default `https://api.razorpay.com`).
    pub razorpay_base_url: String,
    /// The mail server the worker sends through ([`Smtp`]). Unset, every
    /// mail job fails.
    pub smtp: Option<Smtp>,
    /// The Discord bot `onboard_user` joins users with ([`DiscordBot`]).
    /// Unset, onboarding fails.
    pub discord_bot: Option<DiscordBot>,
    /// The Django task names the Rust worker serves
    /// (`MULEARN_RS_WORKER_TASKS`, a comma list, default none): producers
    /// queue these on [`crate::celery::RUST_QUEUE`] and every other Django
    /// task on [`crate::celery::QUEUE`] ([`crate::celery::Broker`]).
    pub worker_tasks: Vec<String>,
}

/// A Discord OAuth app.
#[derive(Debug, Clone)]
pub struct DiscordApp {
    /// `DISCORD_CLIENT_ID`.
    pub client_id: String,
    /// `DISCORD_CLIENT_SECRET`.
    pub client_secret: Secret,
}

/// Reads settings from any name -> value source.
struct Vars<F>(F);

impl<F: Fn(&str) -> Option<String>> Vars<F> {
    fn var(&self, name: &str) -> Result<String> {
        (self.0)(name).with_context(|| format!("missing environment variable {name}"))
    }

    fn var_or(&self, name: &str, default: &str) -> String {
        (self.0)(name).unwrap_or_else(|| default.to_owned())
    }

    fn non_empty(&self, name: &str) -> Option<String> {
        (self.0)(name).filter(|s| !s.is_empty())
    }

    /// python-decouple's `cast=bool`.
    fn decouple_bool(&self, name: &str, default: bool) -> Result<bool> {
        let Some(v) = (self.0)(name) else { return Ok(default) };
        match v.trim().to_lowercase().as_str() {
            "1" | "yes" | "true" | "on" => Ok(true),
            "0" | "no" | "false" | "off" | "" => Ok(false),
            _ => bail!("{name}: not a boolean"),
        }
    }

    fn parse_or<T: std::str::FromStr>(&self, name: &str, default: T) -> Result<T>
    where
        T::Err: std::fmt::Display,
    {
        match (self.0)(name) {
            Some(v) => v.trim().parse().map_err(|e| anyhow::anyhow!("{name}: {e}")),
            None => Ok(default),
        }
    }
}

impl Settings {
    /// Loads `MULEARN_RS_ENV_FILE` (if set) and then reads the environment.
    pub fn from_env() -> Result<Self> {
        if let Ok(path) = std::env::var("MULEARN_RS_ENV_FILE") {
            dotenvy::from_path(&path).with_context(|| format!("reading {path}"))?;
        }
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads every setting through `get` (the environment, or a map in tests).
    ///
    /// ```
    /// let vars = std::collections::HashMap::from([
    ///     ("SECRET_KEY", "k"), ("DATABASE_USER", "u"), ("DATABASE_NAME", "d"), ("MULEARN_RS_BOARD_REFRESH_SECS", "5"),
    /// ]);
    /// let s = platform::config::Settings::from_lookup(|k| vars.get(k).map(|v| (*v).to_owned())).unwrap();
    /// assert_eq!((s.db_name.as_str(), s.db_port, s.board_refresh.as_secs()), ("d", 3306, 5));
    /// ```
    ///
    /// # Errors
    /// A required variable is missing, `SECRET_KEY` is empty, or a number does not parse.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let v = Vars(get);
        let secret_key = v.var("SECRET_KEY")?;
        if secret_key.is_empty() {
            bail!("SECRET_KEY is empty");
        }
        let redis_db = |db: u8| match (v.non_empty("REDIS_HOST"), (v.0)("REDIS_PORT")) {
            (Some(h), Some(p)) => Some(format!("redis://{h}:{p}/{db}")),
            _ => None,
        };
        Ok(Self {
            bind: v.parse_or("MULEARN_RS_BIND", SocketAddr::from(([127, 0, 0, 1], 8200)))?,
            db_host: v.var_or("DATABASE_HOST", "127.0.0.1"),
            db_port: v.parse_or("DATABASE_PORT", 3306)?,
            db_user: v.var("DATABASE_USER")?,
            db_password: Secret(v.var_or("DATABASE_PASSWORD", "")),
            db_name: v.var("DATABASE_NAME")?,
            db_max_connections: v.parse_or("MULEARN_RS_DB_MAX_CONNECTIONS", 32)?,
            db_statement_timeout_ms: v.parse_or("MULEARN_RS_DB_STATEMENT_TIMEOUT_MS", 10_000)?,
            secret_key: Secret(secret_key),
            be_domain_name: v.var_or("BE_DOMAIN_NAME", ""),
            media_public_base_url: v.var_or("MEDIA_PUBLIC_BASE_URL", ""),
            media: media::read(&v)?,
            media_cleanup_dry_run: v.decouple_bool("MEDIA_CLEANUP_DRY_RUN", true)?,
            fr_domain_name: v.var_or("FR_DOMAIN_NAME", ""),
            auth_domain: v.var_or("AUTH_DOMAIN", ""),
            protected_api_key: v.non_empty("PROTECTED_API_KEY").map(Secret),
            org_partner_api_key: v.non_empty("ORG_PARTNER_API_KEY").map(Secret),
            backend_api_key: v.non_empty("BACKEND_API_KEY").map(Secret),
            media_root: PathBuf::from(v.var_or("MULEARN_RS_MEDIA_ROOT", "media")),
            logger_dir: v.non_empty("LOGGER_DIR_PATH").map(PathBuf::from),
            discord_webhook: v.non_empty("DISCORD_WEBHOOK_LINK").map(Secret),
            django_cache_redis: v.non_empty("MULEARN_RS_DJANGO_CACHE_REDIS").or_else(|| redis_db(1)),
            celery_broker_redis: v.non_empty("MULEARN_RS_CELERY_BROKER").or_else(|| redis_db(2)),
            board_refresh: Duration::from_secs(v.parse_or("MULEARN_RS_BOARD_REFRESH_SECS", 60)?),
            request_timeout: Duration::from_secs(v.parse_or("MULEARN_RS_REQUEST_TIMEOUT_SECS", 30)?),
            trusted_proxies: v.parse_or("MULEARN_RS_TRUSTED_PROXIES", 1)?,
            throttle_factor: v.parse_or::<u32>("MULEARN_RS_THROTTLE_FACTOR", 1)?.max(1),
            access: crate::permission::AccessConfig::parse(
                v.non_empty("MULEARN_RS_ACCESS_SOURCE").as_deref(),
                v.non_empty("MULEARN_RS_ACCESS_GRANT_AREAS").as_deref(),
            )
            .map_err(anyhow::Error::msg)?,
            serve_openapi: v.decouple_bool("MULEARN_RS_OPENAPI", false)?,
            gta_rank_url: v.var_or("MULEARN_RS_GTA_RANK_URL", "https://devfolio.vez.social/rank"),
            push_configured: v.decouple_bool("PUSH_ENABLED", true)?
                && (v.0)("FIREBASE_CREDENTIALS").is_some_and(|c| !c.trim().is_empty()),
            firebase_credentials: v.non_empty("FIREBASE_CREDENTIALS").map(Secret),
            fcm_base_url: v.var_or("MULEARN_RS_FCM_BASE_URL", "https://fcm.googleapis.com"),
            qseverse_base_url: v.non_empty("QSEVERSE_BASE_URL"),
            qseverse_api_key: v.non_empty("QSEVERSE_API_KEY").map(Secret),
            system_admin_id: v.non_empty("SYSTEM_ADMIN_ID"),
            discord_app: v
                .non_empty("DISCORD_CLIENT_ID")
                .zip(v.non_empty("DISCORD_CLIENT_SECRET"))
                .map(|(client_id, secret)| DiscordApp { client_id, client_secret: Secret(secret) }),
            discord_api: v.var_or("MULEARN_RS_DISCORD_API", "https://discord.com/api"),
            razorpay: v.non_empty("RAZORPAY_ID").zip(v.non_empty("RAZORPAY_SECRET").map(Secret)),
            razorpay_base_url: v.var_or("MULEARN_RS_RAZORPAY_BASE_URL", "https://api.razorpay.com"),
            smtp: outbound::smtp(&v)?,
            discord_bot: outbound::discord_bot(&v),
            worker_tasks: worker::names(&v.var_or("MULEARN_RS_WORKER_TASKS", "")),
        })
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
