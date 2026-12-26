//! KKEM (`integrations/kkem/…`, Django `api/integrations/kkem/`): account
//! links between μLearn and KKEM's job portal, and KKEM's reads of linked
//! accounts.
//!
//! KKEM's secrets are the `integration` row named `DWMS` ([`Dwms`]): `token`
//! (the bearer key, both directions), `auth_token` (the link passphrase) and
//! `base_url`. The row is read once per request and its values are held as
//! [`Secret`]s; a missing or duplicated row is a 500 logged as configuration
//! (W5-KKM-20).
//!
//! - [`link`]: KKEM's encrypted link data (W5-KKM-3, -7).
//! - [`client`]: the two KKEM calls (W5-KKM-4, -20).
//! - [`store`]: the link transaction (W5-KKM-11, -12, -13).
//! - [`login`], [`authorization`]: the routes that link (W5-KKM-1, -2, -5,
//!   -10, -18, -19); [`mail`]: their mails, queued after the commit
//!   (W5-KKM-21).
//! - [`reads`]: the two public link reads (W5-KKM-4, -7).
//! - [`partner`], [`bulk`]: KKEM's reads behind the partner key (W5-KKM-6,
//!   -14, -15, -16, -22).

pub mod authorization;
pub mod bulk;
pub mod client;
pub mod link;
pub mod login;
pub mod mail;
pub mod partner;
pub mod reads;
pub mod store;

use axum::http::{HeaderMap, header};
use platform::ApiError;
use platform::config::Secret;
use sqlx::MySqlPool;

/// The `integration.name` of KKEM's row (`IntegrationType.KKEM`).
pub const NAME: &str = "DWMS";

/// Refusal of a partner call without the right key.
pub const BAD_HEADER: &str = "Invalid Authorization header";

/// The DWMS row's values.
#[derive(Debug)]
pub struct Dwms {
    /// The row's id (`integration_authorization.integration_id`).
    pub id: String,
    /// The bearer key KKEM sends and μLearn sends to KKEM.
    pub token: Secret,
    passphrase: Option<Secret>,
    base_url: Option<Secret>,
}

impl Dwms {
    /// The one DWMS row.
    ///
    /// # Errors
    /// A 500, logged as configuration, when there is no such row or more
    /// than one (W5-KKM-20).
    pub async fn load(pool: &MySqlPool) -> Result<Self, ApiError> {
        let rows: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT id, token, auth_token, base_url FROM integration WHERE name = ? ORDER BY id LIMIT 2",
        )
        .bind(NAME)
        .fetch_all(pool)
        .await?;
        let found = rows.len();
        let mut rows = rows.into_iter();
        match (rows.next(), rows.next()) {
            (Some((id, token, passphrase, base_url)), None) => Ok(Self {
                id,
                token: Secret::new(token),
                passphrase: passphrase.map(Secret::new),
                base_url: base_url.map(Secret::new),
            }),
            _ => Err(config(&format!("expected one integration row named {NAME}, found {found}"))),
        }
    }

    /// The link passphrase (`auth_token`).
    ///
    /// # Errors
    /// A 500 logged as configuration when it is unset.
    pub fn passphrase(&self) -> Result<&Secret, ApiError> {
        self.passphrase.as_ref().ok_or_else(|| config("the DWMS row has no auth_token"))
    }

    /// KKEM's API origin (`base_url`).
    ///
    /// # Errors
    /// A 500 logged as configuration when it is unset.
    pub fn base_url(&self) -> Result<&str, ApiError> {
        self.base_url.as_ref().map(Secret::expose).ok_or_else(|| config("the DWMS row has no base_url"))
    }
}

/// A 500 for a configuration fault, logged with `what`.
pub fn config(what: &str) -> ApiError {
    ApiError::internal(anyhow::anyhow!("kkem configuration: {what}"))
}

/// The key of an `Authorization` header in Django's reading: the text
/// after `"Bearer "` up to the next space.
///
/// ```
/// use axum::http::HeaderMap;
/// use integrations::kkem::bearer;
/// let mut h = HeaderMap::new();
/// assert_eq!(bearer(&h), None);
/// h.insert("authorization", "Bearer k-1".parse().unwrap());
/// assert_eq!(bearer(&h), Some("k-1"));
/// h.insert("authorization", "Bearer k-1 extra".parse().unwrap());
/// assert_eq!(bearer(&h), Some("k-1"));
/// h.insert("authorization", "Bearer  k-1".parse().unwrap());
/// assert_eq!(bearer(&h), Some(""));
/// h.insert("authorization", "bearer k-1".parse().unwrap());
/// assert_eq!(bearer(&h), None);
/// ```
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    value.strip_prefix("Bearer ")?.split(' ').next()
}

/// Checks KKEM's partner key: the header, then the DWMS row's `token`,
/// compared in constant time; an empty key on either side is refused
/// (W5-KKM-6). Answers the row for the route's own reads.
///
/// # Errors
/// 400 [`BAD_HEADER`]; a 500 when the row is missing.
pub async fn partner(pool: &MySqlPool, headers: &HeaderMap) -> Result<Dwms, ApiError> {
    let given = bearer(headers).filter(|k| !k.is_empty()).ok_or_else(|| ApiError::bad(BAD_HEADER))?;
    let dwms = Dwms::load(pool).await?;
    if dwms.token.expose().is_empty() || !dwms.token.matches(given) {
        return Err(ApiError::bad(BAD_HEADER));
    }
    Ok(dwms)
}
