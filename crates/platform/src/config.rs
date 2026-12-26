//! Runtime configuration from environment variables.
//!
//! The Rust API reads the same variable names as the Django settings
//! (`DATABASE_*`, `SECRET_KEY`, `BE_DOMAIN_NAME`, `AUTH_DOMAIN`, ...), so one
//! `.env` drives both processes during the cutover. Rust-only knobs use the
//! `MULEARN_RS_` prefix. Secrets are wrapped so they never reach logs.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};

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
            fr_domain_name: v.var_or("FR_DOMAIN_NAME", ""),
            auth_domain: v.var_or("AUTH_DOMAIN", ""),
            protected_api_key: v.non_empty("PROTECTED_API_KEY").map(Secret),
            org_partner_api_key: v.non_empty("ORG_PARTNER_API_KEY").map(Secret),
            backend_api_key: v.non_empty("BACKEND_API_KEY").map(Secret),
            media_root: PathBuf::from(v.var_or("MULEARN_RS_MEDIA_ROOT", "media")),
            discord_webhook: v.non_empty("DISCORD_WEBHOOK_LINK").map(Secret),
            django_cache_redis: v.non_empty("MULEARN_RS_DJANGO_CACHE_REDIS").or_else(|| redis_db(1)),
            celery_broker_redis: v.non_empty("MULEARN_RS_CELERY_BROKER").or_else(|| redis_db(2)),
            board_refresh: Duration::from_secs(v.parse_or("MULEARN_RS_BOARD_REFRESH_SECS", 60)?),
            request_timeout: Duration::from_secs(v.parse_or("MULEARN_RS_REQUEST_TIMEOUT_SECS", 30)?),
            trusted_proxies: v.parse_or("MULEARN_RS_TRUSTED_PROXIES", 1)?,
            throttle_factor: v.parse_or::<u32>("MULEARN_RS_THROTTLE_FACTOR", 1)?.max(1),
            gta_rank_url: v.var_or("MULEARN_RS_GTA_RANK_URL", "https://devfolio.vez.social/rank"),
            push_configured: v.decouple_bool("PUSH_ENABLED", true)?
                && (v.0)("FIREBASE_CREDENTIALS").is_some_and(|c| !c.trim().is_empty()),
            firebase_credentials: v.non_empty("FIREBASE_CREDENTIALS").map(Secret),
            fcm_base_url: v.var_or("MULEARN_RS_FCM_BASE_URL", "https://fcm.googleapis.com"),
            qseverse_base_url: v.non_empty("QSEVERSE_BASE_URL"),
            system_admin_id: v.non_empty("SYSTEM_ADMIN_ID"),
            discord_app: v
                .non_empty("DISCORD_CLIENT_ID")
                .zip(v.non_empty("DISCORD_CLIENT_SECRET"))
                .map(|(client_id, secret)| DiscordApp { client_id, client_secret: Secret(secret) }),
            discord_api: v.var_or("MULEARN_RS_DISCORD_API", "https://discord.com/api"),
            razorpay: v.non_empty("RAZORPAY_ID").zip(v.non_empty("RAZORPAY_SECRET").map(Secret)),
            razorpay_base_url: v.var_or("MULEARN_RS_RAZORPAY_BASE_URL", "https://api.razorpay.com"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_is_redacted_in_debug() {
        let s = Secret::new("hunter2");
        assert_eq!(format!("{s:?}"), "<redacted>");
        assert_eq!(s.expose(), "hunter2");
    }

    fn settings(pairs: &[(&str, &str)]) -> Result<Settings> {
        let base = [("SECRET_KEY", "k"), ("DATABASE_USER", "u"), ("DATABASE_NAME", "d")];
        let map: std::collections::HashMap<&str, &str> = base.into_iter().chain(pairs.iter().copied()).collect();
        Settings::from_lookup(|k| map.get(k).map(|v| (*v).to_owned()))
    }

    #[test]
    fn defaults_and_redis_follow_django_names() {
        let s = settings(&[]).unwrap();
        assert_eq!(s.bind, SocketAddr::from(([127, 0, 0, 1], 8200)));
        assert_eq!((s.db_max_connections, s.db_statement_timeout_ms), (32, 10_000));
        assert_eq!(s.request_timeout, Duration::from_secs(30));
        assert_eq!(s.trusted_proxies, 1);
        assert_eq!(settings(&[("MULEARN_RS_TRUSTED_PROXIES", "2")]).unwrap().trusted_proxies, 2);
        assert_eq!(s.throttle_factor, 1);
        assert_eq!(settings(&[("MULEARN_RS_THROTTLE_FACTOR", "1000")]).unwrap().throttle_factor, 1000);
        assert_eq!(settings(&[("MULEARN_RS_THROTTLE_FACTOR", "0")]).unwrap().throttle_factor, 1, "never below 1");
        assert!(s.discord_webhook.is_none() && s.django_cache_redis.is_none() && s.celery_broker_redis.is_none());
        assert!(s.system_admin_id.is_none() && settings(&[("SYSTEM_ADMIN_ID", "")]).unwrap().system_admin_id.is_none());
        assert_eq!(settings(&[("SYSTEM_ADMIN_ID", "sys-1")]).unwrap().system_admin_id.as_deref(), Some("sys-1"));
        let s = settings(&[("REDIS_HOST", "r"), ("REDIS_PORT", "6379"), ("DISCORD_WEBHOOK_LINK", "")]).unwrap();
        assert_eq!(s.django_cache_redis.as_deref(), Some("redis://r:6379/1"));
        assert_eq!(s.celery_broker_redis.as_deref(), Some("redis://r:6379/2"));
        assert!(s.discord_webhook.is_none());
        let s = settings(&[("REDIS_HOST", "r"), ("REDIS_PORT", "1"), ("MULEARN_RS_DJANGO_CACHE_REDIS", "redis://x/1")])
            .unwrap();
        assert_eq!(s.django_cache_redis.as_deref(), Some("redis://x/1"));
    }

    #[test]
    fn the_credential_issuer_is_optional() {
        assert_eq!(settings(&[]).unwrap().qseverse_base_url, None);
        assert_eq!(settings(&[("QSEVERSE_BASE_URL", "")]).unwrap().qseverse_base_url, None);
        let issuer = settings(&[("QSEVERSE_BASE_URL", "https://vc.example")]).unwrap().qseverse_base_url;
        assert_eq!(issuer.as_deref(), Some("https://vc.example"));
    }

    #[test]
    fn the_discord_app_needs_both_halves() {
        let s = settings(&[]).unwrap();
        assert!(s.discord_app.is_none());
        assert_eq!(s.discord_api, "https://discord.com/api");
        assert!(settings(&[("DISCORD_CLIENT_ID", "1")]).unwrap().discord_app.is_none());
        assert!(settings(&[("DISCORD_CLIENT_ID", "1"), ("DISCORD_CLIENT_SECRET", "")]).unwrap().discord_app.is_none());
        let s = settings(&[
            ("DISCORD_CLIENT_ID", "1"),
            ("DISCORD_CLIENT_SECRET", "s3"),
            ("MULEARN_RS_DISCORD_API", "http://f"),
        ])
        .unwrap();
        let app = s.discord_app.unwrap();
        assert_eq!((app.client_id.as_str(), app.client_secret.expose()), ("1", "s3"));
        assert!(!format!("{app:?}").contains("s3"), "the secret is redacted");
        assert_eq!(s.discord_api, "http://f");
    }

    #[test]
    fn the_protected_key_is_optional_and_redacted() {
        assert!(settings(&[]).unwrap().protected_api_key.is_none());
        assert!(settings(&[("PROTECTED_API_KEY", "")]).unwrap().protected_api_key.is_none());
        let s = settings(&[("PROTECTED_API_KEY", "pk-9")]).unwrap();
        assert_eq!(s.protected_api_key.as_ref().map(Secret::expose), Some("pk-9"));
        assert!(!format!("{s:?}").contains("pk-9"), "the key is redacted");
    }

    #[test]
    fn the_partner_key_is_its_own_optional_secret() {
        assert!(settings(&[]).unwrap().org_partner_api_key.is_none());
        assert!(settings(&[("ORG_PARTNER_API_KEY", "")]).unwrap().org_partner_api_key.is_none());
        let authserver = settings(&[("PROTECTED_API_KEY", "pk-9")]).unwrap();
        assert!(authserver.org_partner_api_key.is_none(), "never the authserver's key");
        let s = settings(&[("ORG_PARTNER_API_KEY", "op-7"), ("PROTECTED_API_KEY", "pk-9")]).unwrap();
        let key = s.org_partner_api_key.as_ref().unwrap();
        assert!(key.matches("op-7") && !key.matches("pk-9") && !key.matches("op-"));
        assert!(!format!("{s:?}").contains("op-7"), "the key is redacted");
    }

    #[test]
    fn the_backend_key_is_its_own_optional_secret() {
        assert!(settings(&[("BACKEND_API_KEY", "")]).unwrap().backend_api_key.is_none());
        assert!(settings(&[("PROTECTED_API_KEY", "pk-9")]).unwrap().backend_api_key.is_none());
        let s = settings(&[("BACKEND_API_KEY", "bk-3")]).unwrap();
        assert!(s.backend_api_key.as_ref().is_some_and(|k| k.matches("bk-3")));
        assert!(!format!("{s:?}").contains("bk-3"), "the key is redacted");
    }

    #[test]
    fn push_is_configured_like_django() {
        assert!(!settings(&[]).unwrap().push_configured);
        assert!(!settings(&[("FIREBASE_CREDENTIALS", "  ")]).unwrap().push_configured);
        assert!(settings(&[("FIREBASE_CREDENTIALS", "/x.json")]).unwrap().push_configured);
        let off = [("FIREBASE_CREDENTIALS", "/x.json"), ("PUSH_ENABLED", "Off")];
        assert!(!settings(&off).unwrap().push_configured);
        let bad = [("FIREBASE_CREDENTIALS", "/x.json"), ("PUSH_ENABLED", "maybe")];
        assert!(settings(&bad).unwrap_err().to_string().contains("PUSH_ENABLED"));
        let s = settings(&[("FIREBASE_CREDENTIALS", "/x.json")]).unwrap();
        assert_eq!(s.firebase_credentials.as_ref().map(Secret::expose), Some("/x.json"));
        assert!(!format!("{s:?}").contains("/x.json"), "the credentials are redacted");
        assert_eq!(s.fcm_base_url, "https://fcm.googleapis.com");
        assert!(settings(&[]).unwrap().firebase_credentials.is_none());
        let fake = settings(&[("MULEARN_RS_FCM_BASE_URL", "http://127.0.0.1:1/fcm")]).unwrap();
        assert_eq!(fake.fcm_base_url, "http://127.0.0.1:1/fcm");
    }

    #[test]
    fn razorpay_needs_both_keys_and_hides_the_secret() {
        assert!(settings(&[("RAZORPAY_ID", "rzp")]).unwrap().razorpay.is_none());
        let pairs = [("RAZORPAY_ID", "rzp"), ("RAZORPAY_SECRET", "rs-5"), ("MULEARN_RS_RAZORPAY_BASE_URL", "http://f")];
        let s = settings(&pairs).unwrap();
        assert!(s.razorpay.as_ref().is_some_and(|(id, key)| id == "rzp" && key.matches("rs-5")));
        assert_eq!(s.razorpay_base_url, "http://f");
        assert_eq!(settings(&[]).unwrap().razorpay_base_url, "https://api.razorpay.com");
        assert!(!format!("{s:?}").contains("rs-5"), "the secret is redacted");
    }

    #[test]
    fn bad_values_are_refused() {
        assert!(settings(&[("SECRET_KEY", "")]).unwrap_err().to_string().contains("SECRET_KEY is empty"));
        assert!(settings(&[("DATABASE_PORT", "x")]).unwrap_err().to_string().contains("DATABASE_PORT"));
        let missing = Settings::from_lookup(|k| (k == "SECRET_KEY").then(|| "k".to_owned())).unwrap_err();
        assert!(missing.to_string().contains("DATABASE_USER"));
    }
}
