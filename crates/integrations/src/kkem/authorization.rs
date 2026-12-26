//! `POST kkem/authorization/` (`KKEMAuthorizationAPI.post`): a request to
//! link the caller's account to a KKEM link, confirmed later by mail.
//!
//! Ported by the owner's rule that every working route is ported (C-Q1
//! override), with W5-KKM-1 fixed: the caller must be logged in, may name
//! only their own account, and has a per-user limit. The unverified link
//! row is written as Django writes it ([`store::link`]), and the mail is
//! queued after the commit. Its token is a [`platform::signed`] token bound
//! to its purpose and the link, never a session or login token (W5-KKM-2;
//! [`mail::token`]).
//!
//! The confirmation (`PATCH authorization/{token}/`) always failed on Django
//! (W5-KKM-9) and stays unregistered, as do the two method and path pairs
//! that could never work (W5-KKM-8): they answer 405.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::db::ACTIVE;
use platform::envelope;
use platform::form::Body;
use platform::{ApiError, ApiResult};
use sqlx::MySqlPool;

use super::store::{self, Mode};
use super::{Dwms, link, login, mail};
use crate::IntegrationsState;

/// Success.
pub const REQUESTED: &str = "We've set up your authorization! Please check your email for further instructions.";
/// 403 for an identifier that is not the caller's.
pub const NOT_YOURS: &str = "You can only connect your own μLearn account.";
/// The serializer's fields; any other body key is refused.
pub const FIELDS: [&str; 7] = ["emailOrMuid", "param", "verified", "email", "full_name", "muid", "link_id"];

/// Whether `email_or_muid` is the μID or email of the active account
/// `user_id`.
///
/// # Errors
/// The query fails.
pub async fn names_caller(pool: &MySqlPool, user_id: &str, email_or_muid: &str) -> sqlx::Result<bool> {
    let sql = format!("SELECT 1 FROM `user` u WHERE u.id = ? AND (u.muid = ? OR u.email = ?) AND {ACTIVE}");
    let found: Option<i32> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(email_or_muid)
        .bind(email_or_muid)
        .fetch_optional(pool)
        .await?;
    Ok(found.is_some())
}

/// `POST kkem/authorization/`.
pub async fn request(
    State(st): State<IntegrationsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.limits.requests.check(user.id())?;
    let body = Body::parse_object(&headers, &bytes)?;
    if let Some(unknown) = body.unknown_fields(&FIELDS) {
        return Err(unknown.into_general_error());
    }
    let fields = login::link_fields(&body)?;
    let pool = &st.core.pool;
    if !names_caller(pool, user.id(), &fields.email_or_muid).await? {
        return Err(ApiError::Forbidden(NOT_YOURS.into()));
    }
    let dwms = Dwms::load(pool).await?;
    let data = link::open(dwms.passphrase()?, &fields.param).await?;
    let linked = store::link(&st.core, &dwms, user.id(), &data, Mode::Request).await?;
    let now = chrono::Utc::now().timestamp();
    let token = mail::token(&st.core.settings.secret_key, &linked.link_id, now);
    st.core.celery.hand_off(mail::request(&linked.to, &linked.link_id, &token), "kkem_request_mail");
    Ok(envelope::ok_message(REQUESTED))
}
