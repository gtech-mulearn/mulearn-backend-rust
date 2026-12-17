//! Request authentication: the [`AuthUser`] extractor.
//!
//! A handler that takes `AuthUser` is login-only; one that does not is
//! public. That is the whole policy, visible in each handler's signature,
//! instead of Django's "log only" default mode where a forgotten label left a
//! view open. Public handlers never look at the `Authorization` header, like
//! Django's `@public_endpoint` views, so a visitor with an expired token still
//! gets the public page.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{FromRef, FromRequestParts};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use chrono::Utc;
use moka::future::Cache;
use sqlx::MySqlPool;

use crate::envelope::ApiError;
use crate::token::{Claims, TokenError, TokenVerifier};

/// Whether the user a token names may use the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountState {
    /// Exists and is not suspended.
    Active,
    /// `suspended_at` or `suspended_by` is set.
    Suspended,
    /// No such user.
    Missing,
}

/// Verifies tokens and caches account state (60 s, the bound Django uses for
/// suspensions written straight to SQL).
#[derive(Clone)]
pub struct AuthService {
    verifier: TokenVerifier,
    pool: MySqlPool,
    accounts: Cache<String, AccountState>,
}

impl std::fmt::Debug for AuthService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthService").finish_non_exhaustive()
    }
}

impl AuthService {
    /// A service with a 60-second account-state cache.
    pub fn new(verifier: TokenVerifier, pool: MySqlPool) -> Self {
        let accounts = Cache::builder().max_capacity(200_000).time_to_live(Duration::from_secs(60)).build();
        Self { verifier, pool, accounts }
    }

    /// Every check Django's `authenticated_payload` runs, in the same order.
    pub async fn authenticate(&self, raw: Option<&[u8]>) -> Result<AuthUser, ApiError> {
        let claims = self.verifier.verify_header(raw, Utc::now()).map_err(reject)?;
        match self.account_state(&claims.user_id).await? {
            AccountState::Active => Ok(AuthUser(Arc::new(claims))),
            _ => Err(reject(TokenError::AccountInactive)),
        }
    }

    async fn account_state(&self, user_id: &str) -> Result<AccountState, ApiError> {
        let pool = self.pool.clone();
        let id = user_id.to_owned();
        self.accounts
            .try_get_with(id.clone(), async move { load_account_state(&pool, &id).await })
            .await
            .map_err(|e| ApiError::internal(anyhow::anyhow!("account state: {e}")))
    }
}

async fn load_account_state(pool: &MySqlPool, id: &str) -> Result<AccountState, sqlx::Error> {
    let row: Option<(bool,)> =
        sqlx::query_as("SELECT (suspended_at IS NOT NULL OR suspended_by IS NOT NULL) FROM `user` WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(match row {
        None => AccountState::Missing,
        Some((true,)) => AccountState::Suspended,
        Some((false,)) => AccountState::Active,
    })
}

fn reject(err: TokenError) -> ApiError {
    if err != TokenError::MissingHeader {
        let level_info = matches!(err, TokenError::Expired | TokenError::ExpiryPassed);
        if level_info {
            tracing::info!(reason = err.reason(), "token_rejected");
        } else {
            tracing::warn!(reason = err.reason(), "token_rejected");
        }
    }
    metrics::counter!("mulearn_token_rejected_total", "reason" => err.reason()).increment(1);
    ApiError::Token(err.public_message())
}

/// The caller of a login-only route: a checked main access token whose user
/// exists and is not suspended.
#[derive(Debug, Clone)]
pub struct AuthUser(pub Arc<Claims>);

impl AuthUser {
    /// The caller's user id.
    pub fn id(&self) -> &str {
        &self.0.user_id
    }
}

impl<S> FromRequestParts<S> for AuthUser
where
    AuthService: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        if let Some(user) = parts.extensions.get::<Self>() {
            return Ok(user.clone());
        }
        let service = AuthService::from_ref(state);
        let raw = parts.headers.get(AUTHORIZATION).map(axum::http::HeaderValue::as_bytes);
        let user = service.authenticate(raw).await?;
        tracing::Span::current().record("user_id", user.id());
        parts.extensions.insert(user.clone());
        Ok(user)
    }
}
