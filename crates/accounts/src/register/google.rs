//! A signup with a Google `tempToken`: the address is Google's, the name
//! falls back to Google's, no password is kept, and a password-less
//! account that already has the address gets fresh tokens instead of a
//! twin (Django's "orphan from a prior failed attempt").
//!
//! The holder of the address is found by comparing normalised addresses
//! as bytes. Django matched under the column's collation, which folds
//! accents too, so a Google identity could get the tokens of another
//! password-less account whose address only looked alike (W2-REG-24).
//! The holder's tokens are handed over on the terms of W2-REG-43.

use email_verification::address;
use email_verification::errors::Code;
use email_verification::proof::{self, Via};
use identity::authserver::{self, GoogleProfile};
use platform::envelope::{ApiError, ApiResult};
use platform::form::Errors;
use platform::py;
use platform::request_id::RequestId;
use serde_json::{Map, Value};
use sqlx::MySqlPool;

use super::form::{MENTOR_TIERS, not_an_object};
use super::{Answer, detail};
use crate::AccountsState;

/// The address belongs to an account with a password, or one deleted.
pub const HAS_PASSWORD: &str = "An account with this email already exists. Please sign in normally.";
/// The address belongs to a suspended account.
pub const SUSPENDED: &str = "This account has been suspended.";

/// Where a Google signup goes on.
#[derive(Debug)]
pub enum Outcome {
    /// No account has the address: create one.
    New(GoogleProfile),
    /// A password-less account has it: the answer for that account.
    Existing(Answer),
}

/// The account holding an address.
#[derive(Debug, sqlx::FromRow)]
struct Holder {
    id: String,
    email: String,
    has_password: bool,
    suspended: bool,
    deleted: bool,
}

/// The account whose address normalises to exactly `email`.
async fn holder(pool: &MySqlPool, email: &str) -> sqlx::Result<Option<Holder>> {
    let found: Option<Holder> = sqlx::query_as(
        "SELECT id, email, COALESCE(password, '') <> '' AS has_password,
                (suspended_at IS NOT NULL OR suspended_by IS NOT NULL) AS suspended, deleted_at IS NOT NULL AS deleted
           FROM `user` WHERE email = ? LIMIT 1",
    )
    .bind(email)
    .fetch_optional(pool)
    .await?;
    Ok(found.filter(|h| address::normalize(&h.email) == email))
}

/// Django's `fill_missing_preferred_mentor_tier`: stores a self-service
/// mentor type for a Mentor that has none yet, in one statement.
async fn fill_tier(pool: &MySqlPool, user_id: &str, tier: Option<&Value>) -> sqlx::Result<()> {
    let Some(tier) = tier.and_then(Value::as_str).filter(|t| MENTOR_TIERS.contains(t)) else { return Ok(()) };
    sqlx::query(
        "UPDATE user_settings SET preferred_mentor_tier = ?
          WHERE user_id = ? AND preferred_mentor_tier IS NULL
            AND EXISTS (SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id
                         WHERE l.user_id = ? AND r.title = 'Mentor')",
    )
    .bind(tier)
    .bind(user_id)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Puts Google's address and name into the `user` object of `data`
/// (missing: a fresh one), drops its password, and answers for an
/// account that already has the address.
///
/// A `user` that is not an object is the serializer's error, given before
/// the single-use token is spent (Django crashed on it after, W2-REG-41).
///
/// # Errors
/// The shape error, the authserver's refusal, or the holder's refusal
/// (`email_verification_required` when Google has not verified the address).
pub async fn sign_up(
    st: &AccountsState,
    rid: &RequestId,
    temp_token: &Value,
    data: &mut Map<String, Value>,
) -> ApiResult<Outcome> {
    let mut user = match data.remove("user") {
        None => Map::new(),
        Some(Value::Object(user)) => user,
        Some(other) => {
            let mut e = Errors::default();
            e.set("user", not_an_object(&other));
            return Err(e.into_message_error());
        }
    };
    let profile = authserver::google_profile(&st.core, rid, &py::to_str(temp_token)).await.map_err(ApiError::bad)?;
    let email = address::normalize(&profile.email);
    user.insert("email".into(), Value::String(email.clone()));
    if let Some(name) = profile.full_name.as_ref().filter(|_| !user.get("full_name").is_some_and(py::truthy)) {
        user.insert("full_name".into(), Value::String(name.clone()));
    }
    user.remove("password");
    let tier = user.get("preferred_mentor_tier").cloned();
    data.insert("user".into(), Value::Object(user));
    let Some(h) = holder(&st.core.pool, &email).await? else { return Ok(Outcome::New(profile)) };
    if h.has_password || h.deleted {
        return Err(ApiError::bad(HAS_PASSWORD));
    }
    if h.suspended {
        return Err(ApiError::bad(SUSPENDED));
    }
    if !profile.email_verified {
        return Err(Code::EmailVerificationRequired.into());
    }
    fill_tier(&st.core.pool, &h.id, tier.as_ref()).await?;
    let tokens = authserver::token_for_user(&st.core, rid, &h.id).await.map_err(ApiError::bad)?;
    let mut conn = st.core.pool.acquire().await?;
    proof::mark_if_current(&mut conn, &h.id, &email, Via::Google).await?;
    Ok(Outcome::Existing(Answer { tokens, data: detail(&st.core.pool, &h.id).await? }))
}
