//! `POST dashboard/coupon/verify-coupon/` (`coupon_view.py::CouponApi`):
//! whether a coupon code exists.
//!
//! - No `code` (or a falsy one): 400 `Coupon code is required`.
//! - No `user_coupon_link` row with that code (matched as the column's
//!   collation matches): 400 `Coupon is invalid`.
//! - Otherwise 200 with Django's fixed answer, outside the envelope
//!   (W1-B20, kept as is: [ADR 0027]):
//!   `{"discount_type":"percentage","discount_value":100,"ticket":["bb3a795e-…"]}`.
//!
//! Django let anyone test codes at any rate (W1-B32). Here each client may
//! make 10 requests a minute, every answer counted, and each code (case
//! ignored, as the lookup ignores it) may be tried 10 times a minute,
//! whoever asks. Both refuse with DRF's 429 text and `Retry-After`. A body
//! that is not an object answers 400 `Coupon code is required`; Django
//! answered 500.
//!
//! [ADR 0027]: ../../../docs/adr/0027-four-little-used-public-routes-kept.md

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use platform::client_ip::ClientIp;
use platform::envelope::{ApiError, ApiResult};
use platform::form::Body;
use platform::py::truthy;
use platform::throttle::{Limiter, Rate};
use serde_json::{Value, json};

use crate::SiteState;

/// The ticket every valid code gets.
pub const TICKET: &str = "bb3a795e-060d-4f6d-9bc7-107632589c35";

/// The route's two limits.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Per client address.
    pub client: Limiter,
    /// Per code, lowercased.
    pub code: Limiter,
}

impl Limits {
    /// 10 a minute per client and per code, times `factor` (`Settings::throttle_factor`).
    pub fn new(factor: u32) -> Self {
        let rate = Rate::per_minute(10).times(factor);
        Self { client: Limiter::new("coupon_client", rate), code: Limiter::new("coupon_code", rate) }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(1)
    }
}

/// The text Django's `CharField` compares: Python's `str(value)` for a
/// string, number or boolean; `None` for a list or object.
///
/// ```
/// use serde_json::json;
/// use site::coupon::code_text;
/// assert_eq!(code_text(&json!("MU50")).as_deref(), Some("MU50"));
/// assert_eq!(code_text(&json!(123)).as_deref(), Some("123"));
/// assert_eq!(code_text(&json!(true)).as_deref(), Some("True"));
/// assert_eq!(code_text(&json!(["a"])), None);
/// ```
pub fn code_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "True" } else { "False" }.to_owned()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `POST dashboard/coupon/verify-coupon/`.
pub async fn verify(
    State(st): State<SiteState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    st.coupon.client.check(&ip.to_string())?;
    let body = Body::parse(&headers, &body)?;
    let Some(code) = body.get("code").filter(|v| truthy(v)) else {
        return Err(ApiError::bad("Coupon code is required"));
    };
    let Some(code) = code_text(code) else { return Err(ApiError::bad("Coupon is invalid")) };
    st.coupon.code.check(&code.to_lowercase())?;
    let found: Option<i32> = sqlx::query_scalar("SELECT 1 FROM user_coupon_link WHERE coupon = ? LIMIT 1")
        .bind(&code)
        .fetch_optional(&st.core.pool)
        .await?;
    if found.is_none() {
        return Err(ApiError::bad("Coupon is invalid"));
    }
    let answer = json!({ "discount_type": "percentage", "discount_value": 100, "ticket": [TICKET] });
    Ok((StatusCode::OK, axum::Json(answer)).into_response())
}
