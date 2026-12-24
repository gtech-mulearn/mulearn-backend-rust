//! Request authentication: the [`AuthUser`], [`MaybeUser`] and
//! [`MaybeUserStrict`] extractors.
//!
//! A handler that takes `AuthUser` is login-only; one that takes none of them
//! is public. That is the whole policy, visible in each handler's signature,
//! instead of Django's "log only" default mode where a forgotten label left a
//! view open. Public handlers never look at the `Authorization` header, like
//! Django's `@public_endpoint` views, so a visitor with an expired token still
//! gets the public page.
//!
//! A public page that a login personalises takes `MaybeUser`: a refused token
//! counts as no login, as Django's `JWTUtils.is_logged_in` does. The dashboard
//! calendar takes `MaybeUserStrict`: no token is anonymous, but a token that is
//! sent and refused gets the usual 403/1000 so the client refreshes it
//! ([ADR 0031](../../../docs/adr/0031-bad-token-on-dashboard-calendar-is-403-1000.md)).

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
        match self.check(raw).await? {
            Ok(user) => Ok(user),
            Err(err) => Err(reject(err)),
        }
    }

    /// Like [`Self::authenticate`], but a missing or refused token is `None`.
    /// Only a failure to read the account state is an error.
    pub async fn authenticate_optional(&self, raw: Option<&[u8]>) -> Result<Option<AuthUser>, ApiError> {
        if is_absent(raw) {
            return Ok(None);
        }
        match self.check(raw).await? {
            Ok(user) => Ok(Some(user)),
            Err(err) => {
                tracing::debug!(reason = err.reason(), "token_ignored_on_public_route");
                metrics::counter!("mulearn_token_ignored_total", "reason" => err.reason()).increment(1);
                Ok(None)
            }
        }
    }

    /// The token verdict (inner `Result`), or an error reading the account.
    async fn check(&self, raw: Option<&[u8]>) -> Result<Result<AuthUser, TokenError>, ApiError> {
        let claims = match self.verifier.verify_header(raw, Utc::now()) {
            Ok(claims) => claims,
            Err(err) => return Ok(Err(err)),
        };
        Ok(match self.account_state(&claims.user_id).await? {
            AccountState::Active => Ok(AuthUser(Arc::new(claims))),
            _ => Err(TokenError::AccountInactive),
        })
    }

    /// Drops `user_id`'s cached account state, so a suspension or erasure
    /// written by this process refuses their tokens at once here (other
    /// processes, and Django, within the 60 s bound).
    pub async fn forget(&self, user_id: &str) {
        self.accounts.invalidate(user_id).await;
    }

    async fn account_state(&self, user_id: &str) -> Result<AccountState, ApiError> {
        let pool = self.pool.clone();
        let id = user_id.to_owned();
        crate::memo::get_or_build(&self.accounts, id.clone(), "account state", async move {
            load_account_state(&pool, &id).await
        })
        .await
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

/// No header, or an empty one: Django's `if auth_header:` treats both as no
/// login.
fn is_absent(raw: Option<&[u8]>) -> bool {
    raw.is_none_or(<[u8]>::is_empty)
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

/// The caller of a public route that a login personalises: `Some` for a token
/// that passes every check, `None` for no token or a refused one (Django's
/// `JWTUtils.is_logged_in`).
#[derive(Debug, Clone)]
pub struct MaybeUser(pub Option<AuthUser>);

impl<S> FromRequestParts<S> for MaybeUser
where
    AuthService: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        if let Some(user) = parts.extensions.get::<AuthUser>() {
            return Ok(Self(Some(user.clone())));
        }
        let service = AuthService::from_ref(state);
        let raw = parts.headers.get(AUTHORIZATION).map(axum::http::HeaderValue::as_bytes);
        let user = service.authenticate_optional(raw).await?;
        if let Some(user) = &user {
            tracing::Span::current().record("user_id", user.id());
            parts.extensions.insert(user.clone());
        }
        Ok(Self(user))
    }
}

/// Like [`MaybeUser`], but a token that is sent and refused gets the usual
/// 403/1000 instead of the anonymous answer (ADR 0031).
#[derive(Debug, Clone)]
pub struct MaybeUserStrict(pub Option<AuthUser>);

impl<S> FromRequestParts<S> for MaybeUserStrict
where
    AuthService: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let raw = parts.headers.get(AUTHORIZATION).map(axum::http::HeaderValue::as_bytes);
        if is_absent(raw) {
            return Ok(Self(None));
        }
        AuthUser::from_request_parts(parts, state).await.map(|user| Self(Some(user)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_header_is_no_login() {
        assert!(is_absent(None));
        assert!(is_absent(Some(b"")));
        assert!(!is_absent(Some(b"Bearer x")));
    }

    #[tokio::test]
    async fn forgetting_drops_only_that_accounts_state() {
        let pool = MySqlPool::connect_lazy("mysql://nobody@127.0.0.1:1/none").expect("a lazy pool");
        let auth = AuthService::new(TokenVerifier::new(b"k"), pool);
        auth.accounts.insert("u1".into(), AccountState::Active).await;
        auth.accounts.insert("u2".into(), AccountState::Active).await;
        auth.forget("u1").await;
        assert_eq!(auth.accounts.get("u1").await, None);
        assert_eq!(auth.accounts.get("u2").await, Some(AccountState::Active));
    }
}
