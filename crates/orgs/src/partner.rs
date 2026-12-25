//! The partner institution lists under `api/v1/protected/organisation/`
//! (Django's `GetInstitutionsAPI` and `RetrieveInstitutesAPI`):
//!
//! - `GET institutes/{organisation_type}/{district_name}/`: the
//!   organisations of one type in one district, `{institutions: [{id, title,
//!   code, affiliation, district: {name, zone: {name, state: {name,
//!   country}}}}]}`. The `protectionKey` header must match
//!   `ORG_PARTNER_API_KEY` ([`Settings::org_partner_api_key`]), compared in
//!   constant time; unset, absent or wrong is a 403 with [`INVALID_KEY`]
//!   (W3-ORG-22).
//! - `GET get-institutes/{district_name}/`: public, the Schools and Colleges
//!   of one district, `[{id, title, district}]`, under the public lists'
//!   per-client limit (W3-ORG-24).
//!
//! Both find the district by name (compared folded, as Django's filter), the
//! first by id when names repeat, as Django's `.first()`; an unknown name
//! lists nothing (W3-ORG-20: Django listed the organisations with no
//! district). Both list in id order (Django gave no order).
//!
//! [`Settings::org_partner_api_key`]: platform::config::Settings::org_partner_api_key

use axum::Router;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use platform::client_ip::ClientIp;
use platform::config::Secret;
use platform::envelope::{self, ApiError, ApiResult};
use serde_json::{Value, json};

use crate::OrgsState;

/// The partner routes' prefix.
pub const PROTECTED: &str = "/api/v1/protected/organisation";

/// A refused partner key (Django's text).
pub const INVALID_KEY: &str = "Invalid Key";

/// The header partners send their key in.
pub const KEY_HEADER: &str = "protectionKey";

/// The district a name finds, as a subquery: the first by id.
const DISTRICT: &str = "(SELECT id FROM district WHERE name = ? ORDER BY id LIMIT 1)";

/// The partner routes.
pub fn router() -> Router<OrgsState> {
    Router::new()
        .route(&format!("{PROTECTED}/institutes/{{organisation_type}}/{{district_name}}/"), get(institutions))
        .route(&format!("{PROTECTED}/get-institutes/{{district_name}}/"), get(institutes))
}

/// Whether `headers` carry the partner key `key`; never when it is unset.
///
/// ```
/// use axum::http::HeaderMap;
/// use orgs::partner::key_matches;
/// use platform::config::Secret;
/// let key = Secret::new("k-1");
/// let mut h = HeaderMap::new();
/// assert!(!key_matches(&h, Some(&key)));
/// h.insert("protectionkey", "k-1".parse().unwrap());
/// assert!(key_matches(&h, Some(&key)));
/// assert!(!key_matches(&h, None));
/// h.insert("protectionkey", "k-2".parse().unwrap());
/// assert!(!key_matches(&h, Some(&key)));
/// ```
pub fn key_matches(headers: &HeaderMap, key: Option<&Secret>) -> bool {
    let sent = headers.get(KEY_HEADER).and_then(|v| v.to_str().ok()).filter(|v| !v.is_empty());
    match (key, sent) {
        (Some(key), Some(sent)) => key.matches(sent),
        _ => false,
    }
}

/// One listed organisation with its location chain.
#[derive(sqlx::FromRow)]
struct Located {
    id: String,
    title: String,
    code: String,
    affiliation: Option<String>,
    district: String,
    zone: String,
    state: String,
    country: String,
}

impl Located {
    /// The serializer's shape.
    fn json(self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "code": self.code,
            "affiliation": self.affiliation,
            "district": {"name": self.district, "zone": {"name": self.zone, "state": {
                "name": self.state, "country": self.country}}},
        })
    }
}

/// `GET institutes/{organisation_type}/{district_name}/`, with the partner key.
pub async fn institutions(
    State(st): State<OrgsState>,
    headers: HeaderMap,
    Path((kind, district)): Path<(String, String)>,
) -> ApiResult<Response> {
    if !key_matches(&headers, st.core.settings.org_partner_api_key.as_ref()) {
        return Err(ApiError::Forbidden(INVALID_KEY.to_owned()));
    }
    let sql = format!(
        "SELECT o.id, o.title, o.code, a.title AS affiliation, d.name AS district, z.name AS zone, s.name AS state,
                c.name AS country
           FROM organization o JOIN district d ON d.id = o.district_id JOIN zone z ON z.id = d.zone_id
           JOIN state s ON s.id = z.state_id JOIN country c ON c.id = s.country_id
           LEFT JOIN org_affiliation a ON a.id = o.affiliation_id
          WHERE o.org_type = ? AND o.district_id = {DISTRICT} ORDER BY o.id"
    );
    let rows: Vec<Located> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&kind).bind(&district).fetch_all(&st.core.pool).await?;
    let institutions: Vec<Value> = rows.into_iter().map(Located::json).collect();
    Ok(envelope::ok(&json!({"institutions": institutions})))
}

/// `GET get-institutes/{district_name}/`, public.
pub async fn institutes(
    State(st): State<OrgsState>,
    ClientIp(ip): ClientIp,
    Path(district): Path<String>,
) -> ApiResult<Response> {
    st.public.check(&ip.to_string())?;
    let sql = format!(
        "SELECT o.id, o.title, d.name FROM organization o JOIN district d ON d.id = o.district_id
          WHERE o.org_type IN ('School', 'College') AND o.district_id = {DISTRICT} ORDER BY o.id"
    );
    let rows: Vec<(String, String, String)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&district).fetch_all(&st.core.pool).await?;
    let list: Vec<Value> =
        rows.into_iter().map(|(id, title, district)| json!({"id": id, "title": title, "district": district})).collect();
    Ok(envelope::ok(&list))
}
