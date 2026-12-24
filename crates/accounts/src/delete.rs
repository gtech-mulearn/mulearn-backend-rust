//! `DELETE dashboard/profile/`: a person erases their own account, and
//! `POST dashboard/profile/delete-code/`, which mails the code that proves
//! it is them when the account has no password.
//!
//! Django hard-deleted the row (W2-REG-19; also W2-REG-22, -23, -29 and
//! -30, in the confidential list). Here it is the soft delete of ADR 0012
//! ([`users::erase`]) behind re-authentication: the current password, or,
//! for an account without one (Google sign-ups), a six-digit code mailed to
//! its address. What was proven is checked again under the row lock, so a
//! password or address changed meanwhile does not count. A `USER_DELETE`
//! audit row names the person as their own actor.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use email_verification::account::{Me, me};
use email_verification::codes::{self, Codes, Purpose};
use email_verification::errors::Code;
use email_verification::{address, limit, send_code};
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::form::Body;
use platform::password;
use platform::throttle::{Limiter, Rate};
use platform::time::now_micros;
use serde_json::Value;
use sqlx::MySqlConnection;
use users::erase;

use crate::AccountsState;

/// The success message (Django's).
pub const DELETED: &str = "User deleted successfully";

/// Deletes and code requests per user: each wrong password costs one.
pub const PER_USER: Rate = Rate::per_hour(10);

/// The per-user limiter, scaled by `factor`.
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("account_delete_user", PER_USER.times(factor))
}

/// What the request proved, to be found again under the row lock.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Held {
    /// The password hash the given password matched.
    Hash(String),
    /// The address the code was mailed to.
    Email(String),
}

/// How a request says it is the account's owner.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Claim {
    /// The current password.
    Password(String),
    /// The digits of a mailed code.
    Code(String),
}

/// The claim `body` makes for `me`: an account with a password must give
/// it, one without must give a code.
fn claim(me: &Me, body: &Body) -> Result<Claim, Code> {
    if me.has_password() {
        let given = body.get("password").and_then(Value::as_str).filter(|p| !p.is_empty());
        return given.map(|p| Claim::Password(p.to_owned())).ok_or(Code::DeleteNeedsPassword);
    }
    let code = codes::typed(body.get("code"));
    if code.is_empty() { Err(Code::DeleteNeedsCode) } else { Ok(Claim::Code(code)) }
}

/// Checks `claim` for `me`: what it proved, or the refusal. A code is
/// used up whether or not the erasure then happens.
async fn prove(st: &AccountsState, me: &Me, claim: Claim) -> ApiResult<Held> {
    match claim {
        Claim::Password(given) => {
            let hash = me.password.clone().unwrap_or_default();
            if !password::check_async(given, hash.clone()).await {
                return Err(Code::InvalidPassword.into());
            }
            Ok(Held::Hash(hash))
        }
        Claim::Code(code) => {
            let codes = Codes::new(&st.core.django_cache, &st.core.settings.secret_key);
            Ok(Held::Email(codes.verify(Purpose::Delete, &me.id, &code).await?))
        }
    }
}

/// Whether `held` is still true of an account whose address is `email`
/// and whose password hash is `hash`.
fn holds(held: &Held, email: &str, hash: Option<&str>) -> bool {
    match held {
        Held::Hash(checked) => hash == Some(checked.as_str()),
        Held::Email(sent_to) => address::normalize(email) == *sent_to,
    }
}

/// Whether `held` is still true of `user_id`, read under its row lock.
async fn still_holds(conn: &mut MySqlConnection, user_id: &str, held: &Held) -> sqlx::Result<bool> {
    let (email, hash): (String, Option<String>) =
        sqlx::query_as("SELECT email, password FROM `user` WHERE id = ?").bind(user_id).fetch_one(conn).await?;
    Ok(holds(held, &email, hash.as_deref()))
}

/// The refusal when `held` no longer holds: the password or the address
/// changed since it was proven.
fn stale(held: &Held) -> Code {
    match held {
        Held::Hash(_) => Code::InvalidPassword,
        Held::Email(_) => Code::CodeExpired,
    }
}

/// `POST dashboard/profile/delete-code/`: mails a code to the account's
/// address, `{expires_in, resend_after, sent_to}`. An account with a
/// password is told to use it.
pub async fn send(State(st): State<AccountsState>, user: AuthUser) -> ApiResult<Response> {
    limit(&st.delete, user.id())?;
    let me = me(&st.core.pool, &user).await?;
    if me.has_password() {
        return Err(Code::DeleteNeedsPassword.into());
    }
    let sent = send_code(&st.core, Purpose::Delete, &me.id, &address::normalize(&me.email)).await?;
    Ok(envelope::ok(&sent))
}

/// `DELETE dashboard/profile/` `{password}` or `{code}`.
pub async fn delete(
    State(st): State<AccountsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    limit(&st.delete, user.id())?;
    let me = me(&st.core.pool, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let held = prove(&st, &me, claim(&me, &body)?).await?;
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, &me.id).await?.is_active() {
        return Err(Code::UserNotFound.into());
    }
    if !still_holds(&mut tx, &me.id, &held).await? {
        return Err(stale(&held).into());
    }
    if !erase::erase(&mut tx, &me.id, now_micros()).await? {
        return Err(Code::UserNotFound.into());
    }
    let entry = Entry {
        action: Action::UserDelete,
        actor_id: &me.id,
        subject_id: Some(&me.id),
        ig_id: None,
        entity_name: "user",
        entity_id: &me.id,
        old_data: None,
        new_data: None,
        remarks: Some("erased by its owner (ADR 0012)".to_owned()),
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    erase::after(&st.core, &me.id).await;
    tracing::info!(user = %me.id, "account erased by its owner");
    Ok(envelope::ok_message(DELETED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn me(password: Option<&str>) -> Me {
        Me {
            id: "u1".into(),
            email: "a@b.org".into(),
            email_verified_at: None,
            email_verified_via: None,
            password: password.map(str::to_owned),
        }
    }

    fn body(value: Value) -> Body {
        let Value::Object(map) = value else { panic!("an object") };
        Body::from_json(map)
    }

    #[test]
    fn an_account_with_a_password_must_give_it() {
        let me = me(Some("pbkdf2_sha256$1$s$h"));
        assert_eq!(claim(&me, &body(json!({"password": "pw"}))), Ok(Claim::Password("pw".into())));
        assert_eq!(claim(&me, &body(json!({}))), Err(Code::DeleteNeedsPassword));
        assert_eq!(claim(&me, &body(json!({"password": ""}))), Err(Code::DeleteNeedsPassword));
        assert_eq!(claim(&me, &body(json!({"password": 1}))), Err(Code::DeleteNeedsPassword));
        assert_eq!(
            claim(&me, &body(json!({"code": "123456"}))),
            Err(Code::DeleteNeedsPassword),
            "a code is not enough"
        );
    }

    #[test]
    fn an_account_without_a_password_must_give_a_code() {
        for none in [None, Some("")] {
            let me = me(none);
            assert_eq!(claim(&me, &body(json!({"code": "123 456"}))), Ok(Claim::Code("123456".into())));
            assert_eq!(claim(&me, &body(json!({}))), Err(Code::DeleteNeedsCode));
            assert_eq!(claim(&me, &body(json!({"code": "abc"}))), Err(Code::DeleteNeedsCode));
            assert_eq!(claim(&me, &body(json!({"password": "pw"}))), Err(Code::DeleteNeedsCode));
        }
    }

    #[test]
    fn a_proof_holds_only_while_the_account_is_as_it_was() {
        let hash = Held::Hash("h1".into());
        assert!(holds(&hash, "a@b.org", Some("h1")));
        assert!(!holds(&hash, "a@b.org", Some("h2")), "the password changed");
        assert!(!holds(&hash, "a@b.org", None), "the password was removed");
        let sent = Held::Email("a@b.org".into());
        assert!(holds(&sent, "A@B.org", None), "the address as normalised");
        assert!(holds(&sent, "a@b.org", Some("h1")));
        assert!(!holds(&sent, "c@b.org", None), "the address moved");
    }

    #[test]
    fn a_proof_gone_stale_is_refused_as_its_kind() {
        assert_eq!(stale(&Held::Hash("h".into())), Code::InvalidPassword);
        assert_eq!(stale(&Held::Email("a@b.org".into())), Code::CodeExpired);
    }
}
