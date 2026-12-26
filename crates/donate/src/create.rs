//! `POST order/` (`RazorPayOrderAPI`) and `POST subscription/create/`
//! (`RazorPaySubscriptionAPI`): a Razorpay order, or a plan and a
//! subscription, for the donor's form.
//!
//! - W5-DON-5: the amount goes in exact paise ([`crate::amount`]).
//! - W5-DON-7: the notes carry `donation_name`.
//! - W5-DON-8: a subscription is monthly or yearly ([`crate::form`]).
//! - W5-DON-13: a Razorpay refusal answers 400 with Razorpay's text; any
//!   other failure answers 400 "Error creating order." (Django: 500) or
//!   "Error creating subscription.", logged.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors};
use serde_json::{Value, json};

use crate::DonateState;
use crate::amount::float_text;
use crate::form::{self, Payment};
use crate::razorpay::{Razorpay, RzError};
use crate::receipt::capitalize;

/// Any failure of `order/` but Razorpay's refusal.
pub const ORDER_FAILED: &str = "Error creating order.";
/// Any failure of `subscription/create/` but Razorpay's refusal.
pub const SUBSCRIPTION_FAILED: &str = "Error creating subscription.";

/// `is_organisation` as Python printed it.
fn py_bool(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

/// The order's body for `p`.
///
/// ```
/// use donate::form::{Donor, Payment};
/// let p = Payment { paise: 115, currency: "INR".into(), donor: Donor { name: "A".into(), ..Donor::default() },
///     donation_name: "Gift".into(), donation_type: "one-time" };
/// let b = donate::create::order_body(&p);
/// assert_eq!((b["amount"].as_i64(), b["payment_capture"].as_i64()), (Some(115), Some(1)));
/// assert_eq!((&b["notes"]["amount"], &b["notes"]["is_organisation"]), (&"1.15".into(), &"False".into()));
/// assert_eq!(b["notes"]["donation_name"], "Gift");
/// ```
#[must_use]
pub fn order_body(p: &Payment) -> Value {
    let d = &p.donor;
    json!({
        "amount": p.paise,
        "currency": p.currency,
        "payment_capture": 1,
        "notes": {
            "email": d.email,
            "name": d.name,
            "phone_number": d.phone_number,
            "company": d.company,
            "pan_number": d.pan_number,
            "address": d.address,
            "donation_type": p.donation_type,
            "is_organisation": py_bool(d.is_organisation),
            "amount": float_text(p.paise),
            "donation_name": p.donation_name,
        },
    })
}

/// The donor notes a plan and a subscription share.
fn donor_notes(p: &Payment) -> serde_json::Map<String, Value> {
    let d = &p.donor;
    let notes = json!({
        "donor_name": d.name,
        "donor_email": d.email,
        "donor_phone_number": d.phone_number,
        "donor_pan_number": d.pan_number,
        "donor_address": d.address,
        "company": d.company,
        "is_organisation": py_bool(d.is_organisation),
    });
    notes.as_object().cloned().unwrap_or_default()
}

/// The plan's body for `p`: monthly or yearly, every 1 period.
///
/// ```
/// use donate::form::{Donor, Payment};
/// let p = Payment { paise: 50_050, currency: "INR".into(), donor: Donor::default(),
///     donation_name: String::new(), donation_type: "monthly" };
/// let b = donate::create::plan_body(&p);
/// assert_eq!((&b["period"], &b["interval"]), (&"monthly".into(), &1.into()));
/// assert_eq!(b["item"]["name"], "µLearn Monthly Donation - ₹500");
/// ```
#[must_use]
pub fn plan_body(p: &Payment) -> Value {
    let kind = capitalize(p.donation_type);
    json!({
        "period": p.donation_type,
        "interval": 1,
        "item": {
            "name": format!("µLearn {kind} Donation - ₹{}", p.paise.div_euclid(100)),
            "amount": p.paise,
            "currency": p.currency,
            "description": format!("{kind} recurring donation to µLearn Foundation"),
        },
        "notes": donor_notes(p),
    })
}

/// The subscription's body for `p` on `plan_id`: 12 months or 5 years.
///
/// ```
/// use donate::form::{Donor, Payment};
/// let p = Payment { paise: 100, currency: "INR".into(), donor: Donor::default(),
///     donation_name: "N".into(), donation_type: "yearly" };
/// let b = donate::create::subscription_body(&p, "plan_1");
/// assert_eq!((&b["plan_id"], &b["total_count"]), (&"plan_1".into(), &5.into()));
/// assert_eq!((&b["notes"]["donation_type"], &b["notes"]["amount"]), (&"yearly".into(), &"1.0".into()));
/// assert_eq!(b["notes"]["donation_name"], "N");
/// ```
#[must_use]
pub fn subscription_body(p: &Payment, plan_id: &str) -> Value {
    let mut notes = donor_notes(p);
    notes.insert("donation_type".into(), json!(p.donation_type));
    notes.insert("amount".into(), json!(float_text(p.paise)));
    notes.insert("donation_name".into(), json!(p.donation_name));
    json!({
        "plan_id": plan_id,
        "total_count": if p.donation_type == "monthly" { 12 } else { 5 },
        "quantity": 1,
        "customer_notify": 1,
        "notes": notes,
    })
}

/// A Razorpay failure as the route answers it.
fn refused(e: RzError, failed: &'static str) -> ApiError {
    match e {
        RzError::Refused(text) => ApiError::bad(text),
        RzError::Failed => ApiError::bad(failed),
    }
}

/// `POST order/`: Razorpay's order, verbatim.
///
/// # Errors
/// 429 past the limit; 400 for the form, a Razorpay refusal or failure.
pub async fn order(
    State(st): State<DonateState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    st.limits.order.check(&ip.to_string())?;
    let body = Body::parse(&headers, &body)?;
    let p = form::payment(&body, false).map_err(Errors::into_message_error)?;
    let rz = Razorpay::of(&st.core).map_err(|e| refused(e, ORDER_FAILED))?;
    let order = rz.post("orders", &order_body(&p)).await.map_err(|e| refused(e, ORDER_FAILED))?;
    Ok(envelope::ok(&order))
}

/// `POST subscription/create/`: the subscription's id, plan, status, link,
/// amount in paise, currency and type.
///
/// # Errors
/// 429 past the limit; 400 for the form, a Razorpay refusal or failure.
pub async fn subscription(
    State(st): State<DonateState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    st.limits.subscription.check(&ip.to_string())?;
    let body = Body::parse(&headers, &body)?;
    let p = form::payment(&body, true).map_err(Errors::into_message_error)?;
    let failed = |e| refused(e, SUBSCRIPTION_FAILED);
    let rz = Razorpay::of(&st.core).map_err(failed)?;
    let plan = rz.post("plans", &plan_body(&p)).await.map_err(failed)?;
    let plan_id = plan["id"].as_str().ok_or_else(|| ApiError::bad(SUBSCRIPTION_FAILED))?;
    let sub = rz.post("subscriptions", &subscription_body(&p, plan_id)).await.map_err(failed)?;
    let Some(id) = sub["id"].as_str() else { return Err(ApiError::bad(SUBSCRIPTION_FAILED)) };
    Ok(envelope::ok(&json!({
        "subscription_id": id,
        "plan_id": plan_id,
        "status": sub["status"],
        "short_url": sub.get("short_url").cloned().unwrap_or_else(|| json!("")),
        "amount": p.paise,
        "currency": p.currency,
        "donation_type": p.donation_type,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::form::Donor;

    fn payment(kind: &'static str) -> Payment {
        let donor = Donor {
            name: "A".into(),
            email: "a@b.org".into(),
            is_organisation: true,
            company: "Co".into(),
            ..Donor::default()
        };
        Payment { paise: 1_234_500, currency: "USD".into(), donor, donation_name: String::new(), donation_type: kind }
    }

    #[test]
    fn notes_keep_django_s_keys_and_order() {
        let b = order_body(&payment("monthly"));
        let keys: Vec<&str> = b["notes"].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "email",
                "name",
                "phone_number",
                "company",
                "pan_number",
                "address",
                "donation_type",
                "is_organisation",
                "amount",
                "donation_name"
            ]
        );
        assert_eq!((&b["currency"], &b["notes"]["is_organisation"]), (&json!("USD"), &json!("True")));
        let s = subscription_body(&payment("monthly"), "p");
        assert_eq!(s["total_count"], 12);
        assert_eq!(s["notes"]["donor_email"], "a@b.org");
        assert_eq!(s["notes"]["amount"], "12345.0");
        let plan = plan_body(&payment("yearly"));
        assert_eq!(plan["item"]["description"], "Yearly recurring donation to µLearn Foundation");
        assert_eq!(plan["notes"]["company"], "Co");
        assert!(plan["notes"].get("donation_type").is_none());
    }

    #[test]
    fn failures_answer_their_text() {
        let e = refused(RzError::Refused("Order amount less than minimum amount allowed".into()), ORDER_FAILED);
        assert!(format!("{e:?}").contains("minimum amount"));
        assert!(format!("{:?}", refused(RzError::Failed, SUBSCRIPTION_FAILED)).contains(SUBSCRIPTION_FAILED));
        assert_eq!(py_bool(false), "False");
    }
}
