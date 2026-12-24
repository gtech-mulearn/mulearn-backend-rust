//! The signed-in account's own address: `GET email-verification/status/`,
//! and proving it with `POST …/verify/request/` and `…/verify/confirm/`.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::form::Body;
use platform::time::drf_datetime;
use serde_json::json;
use sqlx::MySqlPool;

use crate::codes::{self, Purpose};
use crate::errors::Code;
use crate::proof::{self, Via};
use crate::{EmailState, address, limit, send_code};

/// The caller's row, as verification needs it.
#[derive(Debug, sqlx::FromRow)]
pub struct Me {
    /// `user.id`.
    pub id: String,
    /// The current address.
    pub email: String,
    /// When it was proven.
    pub email_verified_at: Option<NaiveDateTime>,
    /// How.
    pub email_verified_via: Option<String>,
    /// The password hash, when the account has one.
    pub password: Option<String>,
}

impl Me {
    /// Whether the account signs in with a password (Google-only ones do not).
    pub fn has_password(&self) -> bool {
        self.password.as_deref().is_some_and(|p| !p.is_empty())
    }
}

/// The caller's row, unless the account is gone or suspended.
///
/// # Errors
/// [`Code::UserNotFound`], or the database's.
pub async fn me(pool: &MySqlPool, user: &AuthUser) -> ApiResult<Me> {
    let row = sqlx::query_as(
        "SELECT id, email, email_verified_at, email_verified_via, password FROM `user`
         WHERE id = ? AND suspended_at IS NULL AND suspended_by IS NULL",
    )
    .bind(user.id())
    .fetch_optional(pool)
    .await?;
    row.ok_or_else(|| Code::UserNotFound.into())
}

/// `GET email-verification/status/`: `{email, verified, verified_at, via,
/// has_password}`.
pub async fn status(State(st): State<EmailState>, user: AuthUser) -> ApiResult<Response> {
    let me = me(&st.core.pool, &user).await?;
    Ok(envelope::ok(&json!({
        "email": me.email,
        "verified": me.email_verified_at.is_some(),
        "verified_at": me.email_verified_at.map(drf_datetime),
        "via": me.email_verified_via,
        "has_password": me.has_password(),
    })))
}

/// `POST email-verification/verify/request/`: mails a code to the current
/// address; `{already_verified: true}` when it is proven.
pub async fn request(State(st): State<EmailState>, user: AuthUser) -> ApiResult<Response> {
    limit(&st.users, user.id())?;
    let me = me(&st.core.pool, &user).await?;
    if me.email_verified_at.is_some() {
        return Ok(envelope::ok(&json!({"already_verified": true})));
    }
    Ok(envelope::ok(&send_code(&st.core, Purpose::Account, &me.id, &address::normalize(&me.email)).await?))
}

/// `POST email-verification/verify/confirm/` `{code}`: `{verified: true,
/// verified_at}`. A code sent before the address changed proves nothing.
pub async fn confirm(
    State(st): State<EmailState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    limit(&st.users, user.id())?;
    let me = me(&st.core.pool, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let email = st.codes().verify(Purpose::Account, &me.id, &codes::typed(body.get("code"))).await?;
    let mut conn = st.core.pool.acquire().await?;
    // Fills a NULL proof only while the code's address is still the current
    // one; a proof already there (a racing confirm) is kept.
    proof::mark_if_current(&mut conn, &me.id, &email, Via::Account).await?;
    match proof::verified_at(&mut conn, &me.id).await? {
        Some(at) => Ok(envelope::ok(&json!({"verified": true, "verified_at": drf_datetime(at)}))),
        None => Err(Code::CodeExpired.into()),
    }
}
