//! `POST kkem/login/` (`KKEMIntegrationLogin`): the μLearn password login
//! through the authserver, and with `param` (a KKEM link) the account link.
//!
//! - The route draws on the identity login's per-client limit, shared with
//!   `auth/user-authentication/` (W5-KKM-5).
//! - Without an identifier and a password nothing is called (W5-KKM-19).
//! - The link step runs only after the authserver accepted the password,
//!   and reads only `emailOrMuid` and `param` (W5-KKM-10); the link is made
//!   in [`store::link`], and the success mail is queued after its commit
//!   (W5-KKM-11, -21).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use identity::authserver::{self, UNAVAILABLE, UNEXPECTED};
use platform::client_ip::ClientIp;
use platform::envelope::{self, Message};
use platform::form::{Body, CharSpec, Errors};
use platform::request_id::RequestId;
use platform::{ApiError, ApiResult};
use serde_json::{Value, json};

use super::store::{self, Linked, Mode, NO_ACCOUNT};
use super::{Dwms, link, mail};
use crate::IntegrationsState;

/// Success without a link.
pub const LOGGED_IN: &str = "You have been logged in successfully";
/// Success with a link.
pub const LINKED: &str = "Successfully connected your KKEM & μLearn accounts!";
/// Any refused login.
pub const NO_MATCH: &str =
    "Oops! The username or password didn't match our records. Please double-check and try again.";
/// The authserver could not be used.
pub const DOWN: &str = "The login service is not responding right now. Please try again.";

/// A DRF `CharField()`: required, trimmed, not blank, no length limit.
const TEXT: CharSpec = CharSpec { max_length: None, ..CharSpec::text(0) };

/// The link step's fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkFields {
    /// The account's email or μID.
    pub email_or_muid: String,
    /// KKEM's link data.
    pub param: String,
}

/// `emailOrMuid` and `param` as the serializer validates them; field
/// errors are one general object, as Django sent `serializer.errors`.
///
/// ```
/// use integrations::kkem::login::link_fields;
/// use platform::form::Body;
/// use serde_json::json;
/// let body = Body::from_json(json!({"emailOrMuid": " a@mulearn ", "param": "p", "password": "x"}).as_object().unwrap().clone());
/// let f = link_fields(&body).unwrap();
/// assert_eq!((f.email_or_muid.as_str(), f.param.as_str()), ("a@mulearn", "p"));
/// assert!(link_fields(&Body::from_json(json!({"param": " "}).as_object().unwrap().clone())).is_err());
/// ```
///
/// # Errors
/// 400 with `{field: [message]}` as the general message.
pub fn link_fields(body: &Body) -> Result<LinkFields, ApiError> {
    let mut errors = Errors::default();
    let mut read = |key: &str| match body.char(key, &TEXT, true) {
        Ok(value) => value,
        Err(text) => {
            errors.add(key, text);
            None
        }
    };
    let (email_or_muid, param) = (read("emailOrMuid"), read("param"));
    match (email_or_muid, param) {
        (Some(email_or_muid), Some(param)) if errors.is_empty() => Ok(LinkFields { email_or_muid, param }),
        _ => Err(errors.into_general_error()),
    }
}

/// The serializer's view of a link (`KKEMAuthorization.to_representation`).
pub fn representation(linked: &Linked) -> Value {
    json!({
        "email": linked.to.email, "full_name": linked.to.full_name, "muid": linked.to.muid,
        "link_id": linked.link_id, "verified": linked.verified,
    })
}

/// The text a refused login shows: the authserver unreachable or answering
/// something other than an envelope is [`DOWN`], any refusal [`NO_MATCH`].
///
/// ```
/// use integrations::kkem::login::{DOWN, NO_MATCH, failure};
/// use identity::authserver::{UNAVAILABLE, UNEXPECTED};
/// assert_eq!((failure(UNAVAILABLE), failure(UNEXPECTED), failure("Invalid credentials")), (DOWN, DOWN, NO_MATCH));
/// ```
pub fn failure(text: &str) -> &'static str {
    if text == UNAVAILABLE || text == UNEXPECTED { DOWN } else { NO_MATCH }
}

/// A truthy body value as the form field `requests` would send.
fn form_text(value: Option<&Value>) -> Option<String> {
    value.map(|v| v.as_str().map_or_else(|| platform::py::to_str(v), str::to_owned))
}

/// `POST kkem/login/`.
pub async fn login(
    State(st): State<IntegrationsState>,
    ClientIp(ip): ClientIp,
    rid: RequestId,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.limits.login.check(&ip.to_string())?;
    let body = Body::parse(&headers, &bytes)?;
    let (Some(id), Some(password)) = (form_text(body.truthy("emailOrMuid")), form_text(body.truthy("password"))) else {
        return Err(ApiError::bad(NO_MATCH));
    };
    let tokens = authserver::token_for_password(&st.core, &rid, &id, &password)
        .await
        .map_err(|text| ApiError::bad(failure(&text)))?;
    let token = |key: &str| tokens.get(key).cloned().unwrap_or(Value::Null);
    let mut response = json!({"accessToken": token("accessToken"), "refreshToken": token("refreshToken")});
    if body.truthy("param").is_none() {
        return Ok(envelope::ok_with(&Message::general(LOGGED_IN), &response));
    }
    let fields = link_fields(&body)?;
    let dwms = Dwms::load(&st.core.pool).await?;
    let data = link::open(dwms.passphrase()?, &fields.param).await?;
    let user = store::account(&st.core.pool, &fields.email_or_muid).await?;
    let user = user.ok_or_else(|| ApiError::bad(NO_ACCOUNT))?;
    let linked = store::link(&st.core, &dwms, &user, &data, Mode::Login).await?;
    if linked.told_kkem {
        st.core.celery.hand_off(mail::linked(&linked.to), "kkem_linked_mail");
    }
    response["data"] = representation(&linked);
    Ok(envelope::ok_with(&Message::general(LINKED), &response))
}
