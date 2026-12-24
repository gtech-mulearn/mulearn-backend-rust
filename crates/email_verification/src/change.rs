//! Moving the signed-in account to another address: `POST
//! email-verification/change/request/` mails a code to the new address,
//! `POST …/change/confirm/` makes the change once that inbox has answered.
//!
//! An account with a password must give it first, so a stolen session
//! cannot move the account. The change is the only way an email changes
//! for its owner (the profile edit refuses one), and the new address is
//! proven by the change itself.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::password;
use serde_json::json;

use crate::account::me;
use crate::codes::{self, Purpose};
use crate::errors::Code;
use crate::proof::{self, Via};
use crate::{EmailState, address, in_use, limit, send_code};

/// `POST email-verification/change/request/` `{new_email,
/// current_password}`: `{expires_in, resend_after, sent_to}`.
pub async fn request(
    State(st): State<EmailState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    limit(&st.users, user.id())?;
    let me = me(&st.core.pool, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let new_email = address::normalize_value(body.get("new_email"));
    if !address::is_valid(&new_email) {
        return Err(Code::InvalidEmail.into());
    }
    if !proof::is_change(&me.email, &new_email) {
        return Err(Code::EmailUnchanged.into());
    }
    if me.has_password() {
        let given = body.get("current_password").and_then(|v| v.as_str()).filter(|p| !p.is_empty());
        let Some(given) = given else { return Err(Code::PasswordRequired.into()) };
        let hash = me.password.clone().unwrap_or_default();
        if !password::check_async(given.to_owned(), hash).await {
            return Err(Code::InvalidPassword.into());
        }
    }
    if in_use(&st.core.pool, &new_email, Some(&me.id)).await? {
        return Err(Code::EmailTaken.into());
    }
    Ok(envelope::ok(&send_code(&st.core, Purpose::Change, &me.id, &new_email).await?))
}

/// `POST email-verification/change/confirm/` `{code}`: `{email, verified:
/// true}`. The new address is proven; reset links, login OTPs and codes
/// sent to the old one are revoked, and a proven old inbox is told.
pub async fn confirm(
    State(st): State<EmailState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    limit(&st.users, user.id())?;
    let me = me(&st.core.pool, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let new_email = st.codes().verify(Purpose::Change, &me.id, &codes::typed(body.get("code"))).await?;
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, &me.id).await?.is_active() {
        return Err(Code::UserNotFound.into());
    }
    let old = proof::old(&mut tx, &me.id).await?.ok_or(Code::UserNotFound)?;
    let moved =
        sqlx::query("UPDATE `user` SET email = ? WHERE id = ?").bind(&new_email).bind(&me.id).execute(&mut *tx).await;
    match moved {
        // Someone took the address since the request (the unique key also
        // folds case and accents, as the request's check does).
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => return Err(Code::EmailTaken.into()),
        Err(e) => return Err(ApiError::from(e)),
        Ok(_) => {}
    }
    proof::on_change(&mut tx, &me.id, Some(Via::EmailChange)).await?;
    tx.commit().await?;
    tracing::info!(user = %me.id, "email changed");
    proof::after_change(&st.core, &me.id, &old, &new_email).await;
    Ok(envelope::ok(&json!({"email": new_email, "verified": true})))
}
