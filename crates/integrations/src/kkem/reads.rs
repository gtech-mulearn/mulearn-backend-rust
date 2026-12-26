//! The two public link reads: `user/status/{enc}/` (`KKEMUserStatusAPI`,
//! the μID inside a link) and `user/{enc}/` (`KKEMdetailsFetchAPI`, KKEM's
//! profile of the link's jobseeker). The link is the capability KKEM hands
//! out, so both stay public, sharing one per-client limit (W5-KKM-4, -7).
//! The DWMS row is read once per request.

use axum::extract::{Path, State};
use axum::response::Response;
use platform::client_ip::ClientIp;
use platform::{ApiResult, envelope};
use serde_json::json;

use super::client::Kkem;
use super::{Dwms, link};
use crate::IntegrationsState;

/// `GET user/status/{enc}/`: `{muid: <the link's mu_id> | null}`.
pub async fn status(
    State(st): State<IntegrationsState>,
    ClientIp(ip): ClientIp,
    Path(enc): Path<String>,
) -> ApiResult<Response> {
    st.limits.links.check(&ip.to_string())?;
    let dwms = Dwms::load(&st.core.pool).await?;
    let data = link::open(dwms.passphrase()?, &enc).await?;
    Ok(envelope::ok(&json!({"muid": data.mu_id})))
}

/// `GET user/{enc}/`: KKEM's `data` for the link's jobseeker.
pub async fn details(
    State(st): State<IntegrationsState>,
    ClientIp(ip): ClientIp,
    Path(enc): Path<String>,
) -> ApiResult<Response> {
    st.limits.links.check(&ip.to_string())?;
    let dwms = Dwms::load(&st.core.pool).await?;
    let data = link::open(dwms.passphrase()?, &enc).await?;
    let profile = Kkem::new(&st.core.http, &dwms)?.jobseeker(data.jsid_number()).await?;
    Ok(envelope::ok(&profile))
}
