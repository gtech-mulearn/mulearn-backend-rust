//! Password reset (public): `dashboard/user/forgot-password/`,
//! `reset-password/verify-token/{token}/` and `reset-password/{token}/`.
//!
//! `forgot-password/` answers the same text for every outcome (Django's H4
//! fix), caps one account at three reset mails an hour on Django's own
//! counter (`pwreset:main:<id>`), and queues the mail on Celery after the
//! commit without waiting on the broker. A client may ask 10 times a
//! minute (W2-USR-26): Django had no per-client limit, so one client could
//! mail every account.
//!
//! `reset-password/{token}/` requires a password of at least 8 characters
//! that is not only whitespace, stored as typed (ADR 0014, W2-USR-14):
//! Django accepted none, which made the account's password unusable. In one
//! transaction it locks the token, writes only the password column and
//! deletes every reset token of the user (W2-USR-25, W2-USR-12): Django left
//! older tokens valid, let two confirms both pass and saved the whole user
//! row it had read.
//!
//! The link went to the current inbox, and every email change revokes the
//! links mailed before it, so a confirm also proves the address: an
//! unproven one is marked `password_reset`. The user row is locked before
//! the link, in the order an email change takes them, so the two never
//! deadlock.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::post;
use bytes::Bytes;
use chrono::{Duration, NaiveDateTime};
use email_verification::proof::{self, Via};
use platform::celery::Task;
use platform::client_ip::ClientIp;
use platform::form::{Body, CharSpec, Errors, REQUIRED, char_field};
use platform::throttle::{Limiter, Rate};
use platform::time::now_micros;
use platform::{ApiError, ApiResult, Core, envelope, password};
use serde_json::{Value, json};

/// The answer to every forgot-password request.
pub const SENT: &str = "If an account exists for this email or μID, a password reset link has been sent.";
/// Refusal of a missing, blank or over-long identifier.
pub const REQUIRED_ID: &str = "emailOrMuid is required";
/// Longest identifier looked up, in characters.
pub const MAX_IDENTIFIER: usize = 255;
/// Reset mails one account gets per hour.
pub const PER_HOUR: i64 = 3;
/// How long a reset link lives.
pub const LIFETIME_SECS: i64 = 900;
/// Refusal of an unknown token.
pub const INVALID: &str = "Invalid Token";
/// Refusal of an expired token (which is deleted).
pub const EXPIRED: &str = "Link is expired";
/// Success of a reset.
pub const SAVED: &str = "New Password Saved Successfully";
/// Forgot-password requests per client and minute.
pub const CLIENT_RATE: Rate = Rate::per_minute(10);

/// `cache.add(key, 0, 3600)` then `cache.incr(key)`, as one script.
const COUNT: &str = "redis.call('SET', KEYS[1], 0, 'EX', ARGV[1], 'NX') return redis.call('INCR', KEYS[1])";

/// State of the reset routes.
#[derive(Clone)]
pub struct ResetState {
    /// Shared dependencies.
    pub core: Core,
    /// Forgot-password requests per client.
    pub client: Limiter,
}

/// The reset routes.
pub fn router(core: Core) -> Router {
    let client = Limiter::new("password_reset_client", CLIENT_RATE.times(core.settings.throttle_factor));
    let p = "/api/v1/dashboard/user";
    Router::new()
        .route(&format!("{p}/forgot-password/"), post(forgot))
        .route(&format!("{p}/reset-password/verify-token/{{token}}/"), post(verify))
        .route(&format!("{p}/reset-password/{{token}}/"), post(confirm))
        .with_state(ResetState { core, client })
}

/// The identifier of a forgot-password body: a string, stripped, of 1 to
/// [`MAX_IDENTIFIER`] characters.
///
/// ```
/// use identity::reset::identifier;
/// use serde_json::json;
/// assert_eq!(identifier(Some(&json!("  a@b.c "))), Some("a@b.c".to_owned()));
/// assert_eq!(identifier(Some(&json!("   "))), None);
/// assert_eq!(identifier(Some(&json!(5))), None);
/// assert_eq!(identifier(Some(&json!("é".repeat(255)))).map(|s| s.chars().count()), Some(255));
/// assert_eq!(identifier(Some(&json!("x".repeat(256)))), None);
/// assert_eq!(identifier(None), None);
/// ```
pub fn identifier(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty() && text.chars().count() <= MAX_IDENTIFIER).then(|| text.to_owned())
}

/// The mail task Django queues: `send_email(context, subject, templates)`.
pub fn mail(email: &str, token: &str) -> Task {
    Task::new(
        "mu_celery.task.send_email",
        vec![
            json!({"email": email, "token": token}),
            json!("Password Reset Requested"),
            json!(["forgot_password.html"]),
        ],
    )
    .hidden()
}

/// Whether the account may get another mail this hour. A cache that is
/// absent or fails allows it, as Django's does.
async fn allowed(core: &Core, user_id: &str) -> bool {
    let name = format!("pwreset:main:{user_id}");
    let count: Option<i64> = core.django_cache.eval("password_reset_cap", COUNT, &name, &[3600]).await;
    count.is_none_or(|n| n <= PER_HOUR)
}

/// `POST forgot-password/`.
pub async fn forgot(
    State(st): State<ResetState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.client.check(&ip.to_string())?;
    let body = Body::parse(&headers, &bytes)?;
    let Some(id) = identifier(body.get("emailOrMuid")) else { return Err(ApiError::bad(REQUIRED_ID)) };
    let core = &st.core;
    let user: Option<(String, String)> = sqlx::query_as(concat!(
        "SELECT u.id, u.email FROM `user` u WHERE (u.muid = ? OR u.email = ?) AND ",
        platform::active_user!(),
        " ORDER BY u.id LIMIT 1"
    ))
    .bind(&id)
    .bind(&id)
    .fetch_optional(&core.pool)
    .await?;
    if let Some((user_id, email)) = user
        && !email.is_empty()
        && allowed(core, &user_id).await
    {
        let token = uuid::Uuid::new_v4().to_string();
        let now = now_micros();
        sqlx::query("INSERT INTO forgot_password (id, user_id, expiry, created_at) VALUES (?, ?, ?, ?)")
            .bind(&token)
            .bind(&user_id)
            .bind(now + Duration::seconds(LIFETIME_SECS))
            .bind(now)
            .execute(&core.pool)
            .await?;
        core.celery.hand_off(mail(&email, &token), "password_reset_mail");
    }
    Ok(envelope::ok_message(SENT))
}

async fn token_row(core: &Core, token: &str) -> sqlx::Result<Option<(String, NaiveDateTime, String)>> {
    sqlx::query_as(
        "SELECT f.user_id, f.expiry, u.muid FROM forgot_password f JOIN `user` u ON u.id = f.user_id WHERE f.id = ?",
    )
    .bind(token)
    .fetch_optional(&core.pool)
    .await
}

async fn expire(core: &Core, token: &str) -> ApiError {
    match sqlx::query("DELETE FROM forgot_password WHERE id = ?").bind(token).execute(&core.pool).await {
        Ok(_) => ApiError::bad(EXPIRED),
        Err(e) => e.into(),
    }
}

/// `POST reset-password/verify-token/{token}/`: the μID the link is for.
pub async fn verify(State(st): State<ResetState>, Path(token): Path<String>) -> ApiResult<Response> {
    let Some((_, expiry, muid)) = token_row(&st.core, &token).await? else { return Err(ApiError::bad(INVALID)) };
    if expiry <= now_micros() {
        return Err(expire(&st.core, &token).await);
    }
    Ok(envelope::ok(&json!({"muid": muid})))
}

/// The new password of a reset body, or its field errors.
///
/// ```
/// use identity::reset::new_password;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// assert_eq!(new_password(&body(json!({"password": " pass word "}))).unwrap(), " pass word ");
/// assert!(new_password(&body(json!({}))).is_err());
/// assert!(new_password(&body(json!({"password": "short"}))).is_err());
/// assert!(new_password(&body(json!({"password": null}))).is_err());
/// ```
///
/// # Errors
/// The field errors under `password`.
pub fn new_password(body: &Body) -> Result<String, Errors> {
    let mut errors = Errors::default();
    let spec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: false };
    match body.get("password").map(|v| char_field(v, &spec)) {
        None => errors.add("password", REQUIRED),
        Some(Err(e)) => errors.add("password", e),
        Some(Ok(Some(p))) => match password::new_password_problem(&p) {
            Some(problem) => errors.add("password", problem),
            None => return Ok(p),
        },
        Some(Ok(None)) => errors.add("password", platform::form::NULL),
    }
    Err(errors)
}

/// `POST reset-password/{token}/`.
pub async fn confirm(
    State(st): State<ResetState>,
    Path(token): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let core = &st.core;
    let Some((user_id, expiry, _)) = token_row(core, &token).await? else { return Err(ApiError::bad(INVALID)) };
    if expiry <= now_micros() {
        return Err(expire(core, &token).await);
    }
    let body = Body::parse(&headers, &bytes)?;
    let new = new_password(&body).map_err(Errors::into_response_error)?;
    let hash = password::make_async(new).await.map_err(ApiError::internal)?;

    let mut tx = core.pool.begin().await?;
    // A link of an account erased since it was mailed sets nothing (W2-USR-35).
    if !platform::db::lock_user(&mut tx, &user_id).await?.is_active() {
        return Err(ApiError::bad(INVALID));
    }
    let locked: Option<NaiveDateTime> =
        sqlx::query_scalar("SELECT expiry FROM forgot_password WHERE id = ? AND user_id = ? FOR UPDATE")
            .bind(&token)
            .bind(&user_id)
            .fetch_optional(&mut *tx)
            .await?;
    // Another confirm with this link won the race.
    let Some(expiry) = locked else { return Err(ApiError::bad(INVALID)) };
    if expiry <= now_micros() {
        drop(tx);
        return Err(expire(core, &token).await);
    }
    sqlx::query("UPDATE `user` SET password = ? WHERE id = ?").bind(hash).bind(&user_id).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM forgot_password WHERE user_id = ?").bind(&user_id).execute(&mut *tx).await?;
    proof::mark_current(&mut tx, &user_id, Via::PasswordReset).await?;
    tx.commit().await?;
    Ok(envelope::ok_message(SAVED))
}
