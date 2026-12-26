//! `POST bank-transfer/` (`BankTransferAPI`): a pledge of ₹5,00,000 or more
//! paid by bank transfer, stored unpaid for the foundation to check. No
//! Razorpay call and no mail (as in Django).
//!
//! - W5-DON-11: one INSERT with `payment_status` 'PENDING_VERIFICATION'
//!   (Django wrote 'COMPLETED' first, then a second save).
//! - W5-DON-2: the donor's non-empty fields are never overwritten.
//! - W5-DON-3: 5 a minute per client address.
//! - `proof_url` is an http(s) link.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors};
use platform::time::{now_micros, whole_second};
use serde_json::json;

use crate::DonateState;
use crate::amount;
use crate::donor::Legacy;
use crate::form;
use crate::store::{self, New};

/// The stored status.
pub const PENDING: &str = "PENDING_VERIFICATION";
/// The answer's message.
pub const SUBMITTED: &str = "Bank transfer donation submitted for verification.";
/// Any failure after the form.
pub const FAILED: &str = "Error processing bank transfer.";

/// `POST bank-transfer/`: `{reference_code, amount, status, message}`.
///
/// # Errors
/// 429 past the limit; 400 for the form or [`FAILED`] (logged).
pub async fn bank_transfer(
    State(st): State<DonateState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    st.limits.bank_transfer.check(&ip.to_string())?;
    let body = Body::parse(&headers, &body)?;
    let b = form::bank(&body).map_err(Errors::into_message_error)?;
    let Some(admin) = st.core.settings.system_admin_id.as_deref() else {
        tracing::error!("donate: SYSTEM_ADMIN_ID is not set");
        return Err(ApiError::bad(FAILED));
    };
    let legacy = Legacy { payment_id: "", payment_method: "bank_transfer", paise: b.paise, currency: "INR" };
    let new = New {
        order_id: None,
        payment_id: None,
        payment_method: "bank_transfer",
        paise: b.paise,
        currency: "INR",
        donation_type: b.donation_type,
        donation_name: &b.donation_name,
        is_paid: false,
        status: PENDING,
        reference_code: Some(&b.reference_code),
        proof_url: b.proof_url.as_deref(),
    };
    let now = whole_second(now_micros());
    if let Err(e) = store::record(&st.core.pool, &b.donor, legacy, admin, &new, now).await {
        tracing::error!(error = %e, "donate: a bank transfer was not stored");
        return Err(ApiError::bad(FAILED));
    }
    Ok(envelope::ok(&json!({
        "reference_code": b.reference_code,
        "amount": amount::float(b.paise),
        "status": PENDING,
        "message": SUBMITTED,
    })))
}
