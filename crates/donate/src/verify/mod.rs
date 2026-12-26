//! `POST verify/` (`RazorPayVerification`) and `POST subscription/verify/`
//! (`RazorPaySubscriptionVerification`): Checkout's triple checked, the
//! donor and donation recorded, the receipt answered and its mail queued.
//!
//! The body's ids are read as Django read them (Python's `str()`, "None"
//! when absent); the HMAC binds `order|payment` or `payment|subscription`
//! under the secret and is compared in constant time. Then:
//!
//! 1. One-time: the payment and its order are fetched, the payment must
//!    belong to that order, and the order's notes must carry a donation
//!    type ([`notes`], W5-DON-1). Recurring: the subscription and the
//!    payment are fetched, the subscription's notes likewise.
//! 2. The donor and the donation go in one transaction ([`crate::store`],
//!    W5-DON-6); a payment already recorded is a replay: nothing is
//!    written or mailed, and the stored donation's receipt is answered.
//! 3. The receipt PDF comes from the stored donation (amount, currency,
//!    method, `created_at`) and this donation's notes, never the donor
//!    row, so a receipt shows only what its payer gave.
//! 4. The receipt mail is queued after the commit, first verify only.
//!
//! W5-DON-9: a subscription's donation keeps the payment's amount.
//! W5-DON-13: every failure of `verify/` is 400 "Payment Verification
//! Failed" (Django: 500 for all but the signature); `subscription/verify/`
//! keeps Django's two texts (a signature that is not ASCII is the second,
//! as Django's comparison raised on it).

pub mod notes;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use base64::Engine as _;
use bytes::Bytes;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::time::{now_micros, whole_second};
use serde_json::Value;

use crate::DonateState;
use crate::donor::Legacy;
use crate::mail;
use crate::razorpay::{Razorpay, id_text, path_safe, signed};
use crate::receipt::{self, Receipt};
use crate::store::{self, New, Recorded};
use notes::{Answer, Kind, Notes};

/// Every failure of `verify/`.
pub const VERIFY_FAILED: &str = "Payment Verification Failed";
/// A bad subscription signature (or notes that are no donation's).
pub const SUBSCRIPTION_FAILED: &str = "Subscription Payment Verification Failed";
/// Any other failure of `subscription/verify/`.
pub const SUBSCRIPTION_ERROR: &str = "Error verifying subscription.";

/// Checkout's triple, as text.
struct Triple {
    payment: String,
    source: String,
    signature: String,
}

impl Triple {
    fn read(body: &Body, source: &str) -> Self {
        Self {
            payment: id_text(body.get("razorpay_payment_id")),
            source: id_text(body.get(source)),
            signature: id_text(body.get("razorpay_signature")),
        }
    }

    /// Signed under the secret, and both ids fit a Razorpay path.
    fn checks(&self, rz: &Razorpay<'_>, message: &str) -> bool {
        signed(rz.secret(), message, &self.signature) && path_safe(&self.payment) && path_safe(&self.source)
    }
}

/// `POST verify/`.
///
/// # Errors
/// 429 past the limit; 400 [`VERIFY_FAILED`] for any failure.
pub async fn one_time(
    State(st): State<DonateState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    st.limits.verify.check(&ip.to_string())?;
    let body = Body::parse(&headers, &body)?;
    let t = Triple::read(&body, "razorpay_order_id");
    let failed = || ApiError::bad(VERIFY_FAILED);
    let rz = Razorpay::of(&st.core).map_err(|_| failed())?;
    if !t.checks(&rz, &format!("{}|{}", t.source, t.payment)) {
        return Err(failed());
    }
    let payment = rz.get(&format!("payments/{}", t.payment)).await.map_err(|_| failed())?;
    if payment["order_id"].as_str() != Some(t.source.as_str()) {
        tracing::warn!("donate: a verified payment names another order");
        return Err(failed());
    }
    let order = rz.get(&format!("orders/{}", t.source)).await.map_err(|_| failed())?;
    let notes = Notes::read(&order["notes"], Kind::OneTime).ok_or_else(failed)?;
    let answer = Answer { kind: Kind::OneTime, payment_id: &t.payment, source_id: &t.source, status: None };
    settle(&st, answer, &payment, &notes, VERIFY_FAILED).await
}

/// `POST subscription/verify/`.
///
/// # Errors
/// 429 past the limit; 400 [`SUBSCRIPTION_FAILED`] or [`SUBSCRIPTION_ERROR`].
pub async fn recurring(
    State(st): State<DonateState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    st.limits.subscription_verify.check(&ip.to_string())?;
    let body = Body::parse(&headers, &body)?;
    let t = Triple::read(&body, "razorpay_subscription_id");
    let error = |_| ApiError::bad(SUBSCRIPTION_ERROR);
    let rz = Razorpay::of(&st.core).map_err(error)?;
    // Django's comparison could not take a signature that is not ASCII:
    // its other failure text.
    if !t.signature.is_ascii() {
        return Err(ApiError::bad(SUBSCRIPTION_ERROR));
    }
    if !t.checks(&rz, &format!("{}|{}", t.payment, t.source)) {
        return Err(ApiError::bad(SUBSCRIPTION_FAILED));
    }
    let subscription = rz.get(&format!("subscriptions/{}", t.source)).await.map_err(error)?;
    let payment = rz.get(&format!("payments/{}", t.payment)).await.map_err(error)?;
    let notes =
        Notes::read(&subscription["notes"], Kind::Recurring).ok_or_else(|| ApiError::bad(SUBSCRIPTION_FAILED))?;
    let status = subscription["status"].as_str().unwrap_or_default();
    let answer = Answer { kind: Kind::Recurring, payment_id: &t.payment, source_id: &t.source, status: Some(status) };
    settle(&st, answer, &payment, &notes, SUBSCRIPTION_ERROR).await
}

/// Records the payment (or meets its record), answers the receipt and
/// queues its mail after a first record.
async fn settle(
    st: &DonateState,
    answer: Answer<'_>,
    payment: &Value,
    notes: &Notes,
    failed: &'static str,
) -> ApiResult<Response> {
    let Some(paise) = payment["amount"].as_i64() else {
        tracing::error!("donate: a Razorpay payment without an amount");
        return Err(ApiError::bad(failed));
    };
    let currency = payment["currency"].as_str().unwrap_or("INR");
    let method = payment["method"].as_str().unwrap_or_default();
    let Some(admin) = st.core.settings.system_admin_id.as_deref() else {
        tracing::error!("donate: SYSTEM_ADMIN_ID is not set");
        return Err(ApiError::bad(failed));
    };
    let legacy = Legacy { payment_id: answer.payment_id, payment_method: method, paise, currency };
    let new = New {
        order_id: Some(answer.source_id),
        payment_id: Some(answer.payment_id),
        payment_method: method,
        paise,
        currency,
        donation_type: &notes.donation_type,
        donation_name: &notes.donation_name,
        is_paid: true,
        status: "COMPLETED",
        reference_code: None,
        proof_url: None,
    };
    let now = whole_second(now_micros());
    let (stored, fresh) = match store::record(&st.core.pool, &notes.donor, legacy, admin, &new, now).await? {
        Recorded::Fresh(s) => (s, true),
        Recorded::Replay(s) => (s, false),
    };
    let (label, remarks, kind) = match answer.kind {
        Kind::OneTime => (receipt::one_time_label(&stored.donation_type), receipt::REMARKS, mail::Kind::OneTime),
        Kind::Recurring => {
            (receipt::recurring_label(&stored.donation_type), receipt::RECURRING_REMARKS, mail::Kind::Recurring)
        }
    };
    let number = receipt::invoice_number(stored.created_at);
    let r = Receipt {
        invoice_number: number.clone(),
        date: receipt::date(stored.created_at),
        donor: &notes.donor,
        paise: stored.paise,
        currency: &stored.currency,
        label,
        remarks,
    };
    let pdf = base64::engine::general_purpose::STANDARD.encode(receipt::pdf(&r));
    if fresh {
        let job = mail::job(&stored.id, kind, &notes.donor.email, &number, &pdf);
        st.core.celery.hand_off(job, "donation receipt");
    }
    Ok(envelope::ok(&answer.build(&stored, notes, &pdf, &number)))
}
