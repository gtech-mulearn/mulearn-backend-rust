//! Proving an address before its account exists: `POST
//! register/email-code/` mails a code, `POST register/email-code/verify/`
//! trades it for the token `register/` takes.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiResult};
use platform::form::Body;
use serde_json::json;

use crate::codes::{self, Purpose};
use crate::errors::Code;
use crate::{EmailState, address, in_use, limit, now, send_code, token};

/// `POST register/email-code/` `{email}`: `{expires_in, resend_after,
/// sent_to}`. An address another account has is refused: it signs in.
pub async fn send(
    State(st): State<EmailState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    limit(&st.sends, &ip.to_string())?;
    let body = Body::parse_object(&headers, &bytes)?;
    let email = address::normalize_value(body.get("email"));
    if !address::is_valid(&email) {
        return Err(Code::InvalidEmail.into());
    }
    if in_use(&st.core.pool, &email, None).await? {
        return Err(Code::EmailTaken.into());
    }
    Ok(envelope::ok(&send_code(&st.core, Purpose::Signup, &email, &email).await?))
}

/// `POST register/email-code/verify/` `{email, code}`:
/// `{email_verification_token, expires_in}`.
pub async fn verify(
    State(st): State<EmailState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    limit(&st.checks, &ip.to_string())?;
    let body = Body::parse_object(&headers, &bytes)?;
    let email = address::normalize_value(body.get("email"));
    st.codes().verify(Purpose::Signup, &email, &codes::typed(body.get("code"))).await?;
    let at = i64::try_from(now()).unwrap_or_default();
    let made = token::make(&st.core.settings.secret_key, &email, at);
    Ok(envelope::ok(&json!({"email_verification_token": made, "expires_in": token::TTL})))
}
