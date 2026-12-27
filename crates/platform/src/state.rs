//! Shared dependencies handed to every domain router.

use std::sync::Arc;

use axum::extract::FromRef;
use sqlx::MySqlPool;

use crate::auth::AuthService;
use crate::celery::Broker;
use crate::config::Settings;
use crate::django_cache::DjangoCache;
use crate::media::MediaStore;
use crate::media_worker::MediaWorker;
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
    /// The media worker, when all five `MEDIA_*` settings are set.
    pub media_worker: Option<Arc<MediaWorker>>,
    /// Outbound HTTP client (connection pooling, timeouts).
    pub http: reqwest::Client,
    /// Discord sync queue.
    pub webhooks: Webhooks,
    /// Django's cache (Redis db 1), for cross-system invalidation only.
    pub django_cache: DjangoCache,
    /// Named permission checks (ADR 0021).
    pub permissions: Permissions,
    /// Django's Celery broker, for work its workers do.
    pub celery: Broker,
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
        let django_cache = DjangoCache::connect(settings.django_cache_redis.as_deref()).await?;
        let celery = Broker::connect(settings.celery_broker_redis.as_deref(), &settings.worker_tasks).await?;
        Ok(Self {
            permissions: Permissions::new(pool.clone(), django_cache.clone()).with_config(settings.access.clone()),
            auth: AuthService::new(TokenVerifier::new(settings.secret_key.expose().as_bytes()), pool.clone()),
            media: MediaStore::new(settings.media_root.clone(), &settings.be_domain_name)
                .with_public_base(&settings.media_public_base_url),
            webhooks: Webhooks::start(settings.discord_webhook.clone(), http.clone()),
            media_worker: settings.media.as_ref().map(MediaWorker::new).transpose()?.map(Arc::new),
            settings: Arc::new(settings),
            pool,
            http,
            django_cache,
            celery,
        })
    }
}

/// Lets a module's state hand the auth extractors ([`crate::auth::MaybeUser`]
/// and the others) their [`AuthService`], taken from the state's `core`
/// field. One line per module state, in place of a `FromRef` block each.
///
/// ```
/// #[derive(Clone)]
/// struct ModuleState {
///     core: platform::Core,
/// }
/// platform::auth_from_core!(ModuleState);
/// ```
#[macro_export]
macro_rules! auth_from_core {
    ($state:ty) => {
        impl ::axum::extract::FromRef<$state> for $crate::auth::AuthService {
            fn from_ref(state: &$state) -> Self {
                state.core.auth.clone()
            }
        }
    };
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
