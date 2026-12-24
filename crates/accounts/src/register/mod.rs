//! `POST register/`: signup (Django's `RegisterDataAPI`), with spec A's
//! verify-before-create. Public; a client gets [`RATE`] signups an hour
//! (Django had no limit, W2-REG-28).
//!
//! 1. Top-level values that are falsy in Python are dropped; `tempToken`
//!    and `email_verification_token` are taken out.
//! 2. With a `tempToken`, the Google path ([`google`]): Google's address,
//!    and fresh tokens for a password-less account that already has it.
//! 3. The address must be proven before anything is written: Google's
//!    `email_verified` claim, or a signup token for the normalised address
//!    (`email_verification_required` otherwise; W2-REG-25).
//! 4. The body is checked ([`form`]); a classic signup needs a password.
//! 5. One transaction writes the account ([`create`]), its address marked
//!    proven.
//! 6. The authserver issues tokens: by muid and password, or by id for a
//!    Google account. When it refuses, the account is removed again.
//! 7. A welcome mail is queued; the answer is the tokens plus
//!    `data: {id, muid, email, role, full_name}`.

pub mod create;
pub mod form;
pub mod google;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use email_verification::errors::Code;
use email_verification::proof::Via;
use email_verification::{address, token};
use identity::authserver::{self, Tokens};
use platform::celery::Task;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors};
use platform::request_id::RequestId;
use platform::throttle::{Limiter, Rate};
use platform::{password, py};
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use crate::AccountsState;
use create::Refused;

/// Signups allowed per client and hour.
pub const RATE: Rate = Rate::per_hour(10);
/// A classic signup without a password.
pub const PASSWORD_REQUIRED: &str = "Password is required for email registration.";
/// The welcome mail's subject.
pub const WELCOME_SUBJECT: &str = "YOUR TICKET TO µFAM IS HERE!";

/// The signup limiter at `factor` times [`RATE`].
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("register", RATE.times(factor))
}

/// A signup's answer.
#[derive(Debug)]
pub struct Answer {
    /// The authserver's tokens.
    pub tokens: Tokens,
    /// [`detail`] of the account.
    pub data: Value,
}

impl Answer {
    fn into_response(self) -> Response {
        let mut body = self.tokens;
        body.insert("data".into(), self.data);
        envelope::ok(&Value::Object(body))
    }
}

/// Django's `UserDetailSerializer`: `{id, muid, email, role, full_name}`,
/// `role` being the title of the account's first Mentor or Enabler link.
///
/// # Errors
/// A failed query, or no such account.
pub async fn detail(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Value> {
    let (id, muid, email, full_name, role): (String, String, String, String, Option<String>) = sqlx::query_as(
        "SELECT u.id, u.muid, u.email, u.full_name,
                (SELECT r.title FROM user_role_link l JOIN role r ON r.id = l.role_id
                  WHERE l.user_id = u.id AND r.title IN ('Mentor', 'Enabler') ORDER BY l.id LIMIT 1)
           FROM `user` u WHERE u.id = ?",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(json!({"id": id, "muid": muid, "email": email, "role": role, "full_name": full_name}))
}

/// The welcome mail (`send_email(context, subject, templates)`).
///
/// ```
/// let task = accounts::register::welcome_mail(serde_json::json!({"email": "a@b.org"}));
/// assert_eq!(task.name, "mu_celery.task.send_email");
/// assert_eq!(task.args[2], serde_json::json!(["user_registration.html"]));
/// ```
pub fn welcome_mail(detail: Value) -> Task {
    Task::new("mu_celery.task.send_email", vec![detail, json!(WELCOME_SUBJECT), json!(["user_registration.html"])])
        .hidden()
}

/// The body's top-level values that Python finds truthy.
fn truthy_fields(body: &Body) -> Map<String, Value> {
    body.keys().filter_map(|k| body.truthy(k).map(|v| (k.to_owned(), v.clone()))).collect()
}

/// Normalises a classic signup's address where it enters (spec A §3.1);
/// anything but text becomes `""`, which proves nothing.
fn normalize_email(data: &mut Map<String, Value>) {
    if let Some(Value::Object(user)) = data.get_mut("user")
        && user.get("email").is_some_and(py::truthy)
    {
        let email = address::normalize_value(user.get("email"));
        user.insert("email".into(), Value::String(email));
    }
}

/// The address the signup names, as text (`""` when none).
fn email_of(data: &Map<String, Value>) -> String {
    data.get("user").and_then(|u| u.get("email")).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// `POST register/`.
pub async fn register(
    State(st): State<AccountsState>,
    ClientIp(ip): ClientIp,
    rid: RequestId,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    st.register.check(&ip.to_string())?;
    let mut data = truthy_fields(&Body::parse_object(&headers, &body)?);
    let temp_token = data.remove("tempToken");
    let proof_token = data.remove("email_verification_token");
    let via = if let Some(t) = &temp_token {
        match google::sign_up(&st, &rid, t, &mut data).await? {
            google::Outcome::Existing(answer) => return Ok(answer.into_response()),
            google::Outcome::New(profile) if profile.email_verified => Via::Google,
            google::Outcome::New(_) => return Err(Code::EmailVerificationRequired.into()),
        }
    } else {
        normalize_email(&mut data);
        let now = chrono::Utc::now().timestamp();
        if !token::proves(&st.core.settings.secret_key, proof_token.as_ref(), &email_of(&data), now) {
            return Err(Code::EmailVerificationRequired.into());
        }
        Via::Signup
    };
    let signup = form::read(&st.core.pool, &data).await?.map_err(Errors::into_message_error)?;
    let password = match (via, &signup.user.password) {
        (Via::Google, _) => None,
        (_, Some(p)) => Some(p.clone()),
        (_, None) => return Err(ApiError::bad(PASSWORD_REQUIRED)),
    };
    let hash = match &password {
        Some(p) => Some(password::make_async(p.clone()).await.map_err(ApiError::internal)?),
        None => None,
    };
    let created = match create::create(&st.core.pool, &signup, hash.as_deref(), via).await {
        Ok(created) => created,
        Err(Refused::Taken(e)) => {
            let mut nested = Errors::default();
            nested.set("user", Value::Object(e.0));
            return Err(nested.into_message_error());
        }
        Err(Refused::Db(err)) => return Err(err.into()),
    };
    let grouped = !signup.user.groups.is_empty();
    if grouped {
        st.core.django_cache.bump_ig_list().await;
    }
    let tokens = match &password {
        Some(p) => authserver::token_for_password(&st.core, &rid, &created.muid, p).await,
        None => authserver::token_for_user(&st.core, &rid, &created.id).await,
    };
    let tokens = match tokens {
        Ok(tokens) => tokens,
        Err(text) => {
            if let Err(err) = create::undo(&st.core.pool, &created.id).await {
                tracing::error!(error = %err, user = %created.id, "signup without tokens not removed");
            }
            if grouped {
                st.core.django_cache.bump_ig_list().await;
            }
            return Err(ApiError::bad(text));
        }
    };
    let data = detail(&st.core.pool, &created.id).await?;
    st.core.celery.hand_off(welcome_mail(data.clone()), "welcome_mail");
    Ok(Answer { tokens, data }.into_response())
}
