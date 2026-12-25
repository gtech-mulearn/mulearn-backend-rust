//! `POST transfer/` (Django's `TransferAPI`), for Admins and holders of the
//! Manage Organization capability: `from_id` and `to_id` name two
//! organisations by code, and the first is merged into the second by
//! [`run::merge`] (owner Q2; W3-ORG-7: Django moved only the memberships
//! and deleted the rest with the source, outside a transaction). The body
//! and messages stay Django's; one organisation named twice is refused
//! ([`super::ITSELF`]; W3-ORG-23), and so are two organisations of
//! different types ([`super::OTHER_TYPE`]; W4-ORG-8).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::capability::kind;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::permission::{Access, PERMISSION_REQUIRED_MESSAGE, Permission};
use platform::py::to_str;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::{ITSELF, OTHER_TYPE, merged_away, run, same_type};
use crate::OrgsState;
use crate::institute::write::Stored;

/// No organisation with the `from_id` code.
pub const NO_FROM: &str = "From Organisations not present";
/// No organisation with the `to_id` code.
pub const NO_TO: &str = "To Organisations not present";
/// A transfer done.
pub const TRANSFERRED: &str = "Organisations transferred successfully";

/// The code a body value names, as Django's `filter(code=value)` reads it:
/// `None` for absent or null (no organisation), else Python's `str()`.
///
/// ```
/// use orgs::merge::transfer::code_of;
/// use serde_json::json;
/// assert_eq!(code_of(Some(&json!("cet"))), Some("cet".into()));
/// assert_eq!(code_of(Some(&json!(7))), Some("7".into()));
/// assert_eq!(code_of(Some(&json!(null))), None);
/// assert_eq!(code_of(None), None);
/// ```
pub fn code_of(value: Option<&Value>) -> Option<String> {
    value.filter(|v| !v.is_null()).map(to_str)
}

/// The organisation a body value names, or the refusal `text`.
async fn named(conn: &mut MySqlConnection, value: Option<&Value>, text: &str) -> ApiResult<Stored> {
    let found = match code_of(value) {
        Some(code) => run::by_code(conn, &code).await?,
        None => None,
    };
    found.ok_or_else(|| refused(text))
}

/// A transfer's refusal: Django's `response: [text]`.
fn refused(text: &str) -> ApiError {
    ApiError::bad_response(json!([text]))
}

/// The locked `(dest, source)` of a transfer, or its refusal: a source
/// gone since it was read is [`NO_FROM`], a destination gone is [`NO_TO`],
/// and two types are [`OTHER_TYPE`].
fn locked(pair: (Option<Stored>, Option<Stored>)) -> ApiResult<(Stored, Stored)> {
    match pair {
        (_, None) => Err(refused(NO_FROM)),
        (None, _) => Err(refused(NO_TO)),
        (Some(dest), Some(source)) if !same_type(&dest.org_type, &source.org_type) => Err(refused(OTHER_TYPE)),
        (Some(dest), Some(source)) => Ok((dest, source)),
    }
}

/// Django's `capability_required("Manage Organization")`: verified Admins,
/// and the capability's holders (by role or by user).
async fn allowed(st: &OrgsState, user: &AuthUser) -> ApiResult<()> {
    let permissions = &st.core.permissions;
    if matches!(permissions.access(user, Permission::OrgManage).await?, Access::Everywhere) {
        return Ok(());
    }
    let roles = permissions.roles(user.id()).await?;
    if permissions.capabilities().grants(kind::MANAGE_ORGANIZATION).await?.holds(user.id(), &roles) {
        return Ok(());
    }
    Err(ApiError::Forbidden(PERMISSION_REQUIRED_MESSAGE.to_owned()))
}

/// `POST transfer/` with `from_id` and `to_id`.
pub async fn transfer(
    State(st): State<OrgsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    allowed(&st, &user).await?;
    let body = Body::parse_object(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let source = named(&mut tx, body.get("from_id"), NO_FROM).await?;
    let dest = named(&mut tx, body.get("to_id"), NO_TO).await?;
    if source.id == dest.id {
        return Err(refused(ITSELF));
    }
    let (dest, source) = locked(run::lock_pair(&mut tx, &dest.id, &source.id).await?)?;
    run::merge(&mut tx, &dest, &source, user.id(), Action::OrgTransfer).await?;
    tx.commit().await?;
    merged_away(&st, &source);
    Ok(envelope::ok(&json!([TRANSFERRED])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::run::sample;
    use crate::merge::tests::parts;

    #[test]
    fn a_locked_transfer_refuses_what_went_and_other_types() {
        let (dest, source) = (sample("d", "Community"), sample("s", "COMMUNITY"));
        assert_eq!(locked((Some(dest.clone()), Some(source.clone()))).unwrap(), (dest.clone(), source.clone()));
        let bad = |pair| parts(locked(pair).unwrap_err());
        let no_message: Vec<Value> = Vec::new();
        assert_eq!(bad((Some(dest.clone()), None)), (no_message.clone(), json!([NO_FROM])), "the source went");
        assert_eq!(bad((None, None)), (no_message.clone(), json!([NO_FROM])));
        assert_eq!(bad((None, Some(source))), (no_message.clone(), json!([NO_TO])), "the destination went");
        assert_eq!(bad((Some(dest), Some(sample("s", "School")))), (no_message, json!([OTHER_TYPE])));
    }
}
