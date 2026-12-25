//! `POST register/lc/user-validation/` (Django's
//! `LearningCircleUserViewAPI`) and `POST register/email-verification/`
//! (`UserEmailVerificationAPI`).
//!
//! - `lc/user-validation/`: login. The `muid` header names an active user;
//!   the answer is `{id, muid, name, email, phone}`. A caller sees only
//!   themselves unless they are a verified Admin or hold the `LC Reports`
//!   capability; for anyone else another muid and an unknown one get the
//!   same "Invalid muid", as in Django.
//! - `email-verification/`: public. `{value: true}` "This email already
//!   exists" when any account, suspended ones included, has the email (as
//!   MySQL compares it), else `{value: false}` "User email not exist".
//!   W2-REG-28: a client may ask [`EMAIL_RATE`] times an hour.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::capability::kind;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::{Access, Permission};
use platform::py;
use platform::throttle::{Limiter, Rate};
use serde_json::{Value, json};

use crate::AccountsState;

/// Email checks allowed per client and hour (W2-REG-28).
pub const EMAIL_RATE: Rate = Rate::per_hour(30);

/// The email-check limiter at `factor` times [`EMAIL_RATE`].
pub fn email_limiter(factor: u32) -> Limiter {
    Limiter::new("register_email_check", EMAIL_RATE.times(factor))
}

/// The `muid` header, stripped; `None` when missing or blank.
///
/// ```
/// use axum::http::HeaderMap;
/// let mut h = HeaderMap::new();
/// assert_eq!(accounts::lookups::muid_header(&h), None);
/// h.insert("muid", " a@mulearn ".parse().unwrap());
/// assert_eq!(accounts::lookups::muid_header(&h).as_deref(), Some("a@mulearn"));
/// h.insert("muid", "  ".parse().unwrap());
/// assert_eq!(accounts::lookups::muid_header(&h), None);
/// ```
pub fn muid_header(headers: &HeaderMap) -> Option<String> {
    let text = headers.get("muid")?.to_str().ok()?;
    let muid = py::strip(text);
    (!muid.is_empty()).then(|| muid.to_owned())
}

/// Whether the caller may look up anyone: a verified Admin or a holder
/// of `LC Reports`.
async fn sees_everyone(st: &AccountsState, user: &AuthUser) -> ApiResult<bool> {
    let permissions = &st.core.permissions;
    if matches!(permissions.access(user, Permission::UserManage).await?, Access::Everywhere) {
        return Ok(true);
    }
    let roles = permissions.roles(user.id()).await?;
    Ok(permissions.capabilities().grants(kind::LC_REPORTS).await?.holds(user.id(), &roles))
}

/// `POST lc/user-validation/`.
pub async fn lc_user(State(st): State<AccountsState>, user: AuthUser, headers: HeaderMap) -> ApiResult<Response> {
    let invalid = || ApiError::bad("Invalid muid");
    let muid = muid_header(&headers).ok_or_else(invalid)?;
    let mut sql = String::from(concat!(
        "SELECT u.id, u.muid, u.full_name, u.email, u.mobile FROM `user` u WHERE u.muid = ? AND ",
        platform::active_user!()
    ));
    let everyone = sees_everyone(&st, &user).await?;
    if !everyone {
        sql.push_str(" AND u.id = ?");
    }
    let query = sqlx::query_as::<_, (String, String, String, String, Option<String>)>(sqlx::AssertSqlSafe(sql));
    let query = if everyone { query.bind(&muid) } else { query.bind(&muid).bind(user.id()) };
    let (id, muid, name, email, phone) = query.fetch_optional(&st.core.pool).await?.ok_or_else(invalid)?;
    Ok(envelope::ok(&json!({"id": id, "muid": muid, "name": name, "email": email, "phone": phone})))
}

/// `POST email-verification/`.
pub async fn email_taken(
    State(st): State<AccountsState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.email_checks.check(&ip.to_string())?;
    let body = Body::parse(&headers, &bytes)?;
    let email = match body.get("email") {
        None | Some(Value::Null) => None,
        Some(v) => Some(py::to_str(v)),
    };
    let taken = match email {
        None => false,
        Some(email) => {
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM `user` WHERE email = ? LIMIT 1")
                .bind(email)
                .fetch_one(&st.core.pool)
                .await?
                > 0
        }
    };
    let text = if taken { "This email already exists" } else { "User email not exist" };
    Ok(envelope::ok_with(&Message::general(text), &json!({ "value": taken })))
}
