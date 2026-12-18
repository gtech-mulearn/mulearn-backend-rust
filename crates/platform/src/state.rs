//! Shared dependencies handed to every domain router.

use std::sync::Arc;

use axum::extract::FromRef;
use sqlx::MySqlPool;

use crate::auth::AuthService;
use crate::config::Settings;
use crate::media::MediaStore;
use crate::permission::Permissions;
use crate::token::TokenVerifier;
use crate::webhook::Webhooks;

/// Process-wide dependencies. Cheap to clone (all fields are handles).
#[derive(Clone)]
pub struct Core {
    /// Startup configuration.
    pub settings: Arc<Settings>,
    /// MySQL pool.
    pub pool: MySqlPool,
    /// Token checks and account-state cache.
    pub auth: AuthService,
    /// Picture URLs.
    pub media: MediaStore,
    /// Outbound HTTP client (connection pooling, timeouts).
    pub http: reqwest::Client,
    /// Discord sync queue.
    pub webhooks: Webhooks,
    /// Django's cache (Redis db 1), for cross-system invalidation only.
    pub django_cache: Option<redis::aio::ConnectionManager>,
    /// Named permission checks (ADR 0021).
    pub permissions: Permissions,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core").field("settings", &self.settings).finish_non_exhaustive()
    }
}

impl Core {
    /// Builds the dependencies from settings and an open pool.
    pub async fn new(settings: Settings, pool: MySqlPool) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(5))
            .timeout(std::time::Duration::from_secs(30))
            .pool_idle_timeout(std::time::Duration::from_secs(60))
            .build()?;
        let django_cache = match &settings.django_cache_redis {
            Some(url) => {
                let client = redis::Client::open(url.as_str())?;
                match redis::aio::ConnectionManager::new(client).await {
                    Ok(conn) => Some(conn),
                    Err(err) => {
                        tracing::warn!(error = %err, "Django cache unreachable; cross-system invalidation disabled");
                        None
                    }
                }
            }
            None => None,
        };
        Ok(Self {
            permissions: Permissions::new(pool.clone(), django_cache.clone()),
            auth: AuthService::new(TokenVerifier::new(settings.secret_key.expose().as_bytes()), pool.clone()),
            media: MediaStore::new(settings.media_root.clone(), &settings.be_domain_name)
                .with_public_base(&settings.media_public_base_url),
            webhooks: Webhooks::start(settings.discord_webhook.clone(), http.clone()),
            settings: Arc::new(settings),
            pool,
            http,
            django_cache,
        })
    }
}

impl FromRef<Core> for AuthService {
    fn from_ref(core: &Core) -> Self {
        core.auth.clone()
    }
}

impl FromRef<Core> for Permissions {
    fn from_ref(core: &Core) -> Self {
        core.permissions.clone()
    }
}
