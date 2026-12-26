//! `verify/` and `subscription/verify/`.

use base64::Engine as _;
use serde_json::{Value, json};

use super::{Desk, RECEIPT, donor_form, sign};
use crate::common::worker_bodies;

/// An order made through `order/`: its id.
async fn order(d: &Desk, email: &str, amount: &str) -> String {
    let res = d.post("order/", &donor_form(email, &json!(amount)), "198.51.100.1").await;
    res.ok()["id"].as_str().unwrap().to_owned()
}

fn triple(order: &str, payment: &str) -> Value {
    json!({"razorpay_order_id": order, "razorpay_payment_id": payment,
           "razorpay_signature": sign(&format!("{order}|{payment}"))})
}

/// The receipt jobs queued for donation `id`.
async fn receipts(id: &str) -> Vec<Value> {
    worker_bodies(RECEIPT).await.into_iter().filter(|b| b[0][0] == id).collect()
}

/// Waits up to 2.5 s for donation `id`'s receipt jobs.
async fn wait_receipts(id: &str) -> Vec<Value> {
    for _ in 0..50 {
        let jobs = receipts(id).await;
        if !jobs.is_empty() {
            return jobs;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Vec::new()
}

async fn donation_id(d: &Desk, payment: &str) -> String {
    sqlx::query_scalar("SELECT id FROM donation WHERE payment_id = ?").bind(payment).fetch_one(d.pool()).await.unwrap()
}

#[tokio::test]
async fn a_verified_payment_is_recorded_once_and_receipted() {
    let Some(d) = Desk::start().await else { return };
    let email = d.email("one");
    let order_id = order(&d, &email, "1500.50").await;
    let payment = d.rz.pay(&order_id, 150_050, "upi");
    let res = d.post("verify/", &triple(&order_id, &payment), "198.51.100.2").await;
    let body = res.ok().clone();
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "Amount",
            "Currency",
            "payment_id",
            "Payment_method",
            "Name",
            "Email",
            "Phone Number",
            "PAN number",
            "Address",
            "invoice_pdf",
            "invoice_number"
        ]
    );
    assert_eq!(
        (
            &body["Amount"],
            &body["Currency"],
            &body["payment_id"],
            &body["Payment_method"],
            &body["Name"],
            &body["Email"]
        ),
        (&json!(1500.5), &json!("INR"), &json!(payment), &json!("upi"), &json!("Asha Nair"), &json!(email))
    );
    let number = body["invoice_number"].as_str().unwrap();
    assert!(number.starts_with("MUL") && number.len() == 17, "{number}");
    let pdf = base64::engine::general_purpose::STANDARD.decode(body["invoice_pdf"].as_str().unwrap()).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(pdf.starts_with(b"%PDF-1.4") && text.contains(&format!("({number})")) && text.contains("(Rs. 1,500.50)"));
    assert!(text.contains("(\\(One Time Donation\\))") && text.contains("(Asha Nair)"));
    assert_eq!(
        d.donations().await,
        [(
            Some(payment.clone()),
            "1500.50".into(),
            "one-time".into(),
            "COMPLETED".into(),
            true,
            Some("In memory".into())
        )]
    );
    let donors = d.donors().await;
    assert_eq!(donors.len(), 1);
    assert_eq!((donors[0].0.as_str(), donors[0].1.as_str()), (email.as_str(), "Asha Nair"));
    let id = donation_id(&d, &payment).await;
    let jobs = wait_receipts(&id).await;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0][0], json!([id, "one-time", email, number, body["invoice_pdf"]]));

    // The same triple again: the same receipt, no new row, no new mail.
    let again = d.post("verify/", &triple(&order_id, &payment), "198.51.100.2").await;
    assert_eq!(again.ok(), &body);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(d.donations().await.len(), 1);
    assert_eq!(receipts(&id).await.len(), 1);
    d.finish().await;
}

#[tokio::test]
async fn a_payment_that_is_no_donation_is_refused() {
    let Some(d) = Desk::start().await else { return };
    let email = d.email("no");
    let order_id = order(&d, &email, "100").await;
    let payment = d.rz.pay(&order_id, 10_000, "card");
    let ip = "198.51.100.3";
    let mut forged = triple(&order_id, &payment);
    forged["razorpay_signature"] = json!(sign(&format!("{order_id}|pay_other")));
    d.post("verify/", &forged, ip).await.assert_bad("Payment Verification Failed");
    d.post("verify/", &json!({"razorpay_order_id": order_id}), ip).await.assert_bad("Payment Verification Failed");
    // Signed, but the payment belongs to another order.
    let other = order(&d, &email, "100").await;
    d.post("verify/", &triple(&other, &payment), ip).await.assert_bad("Payment Verification Failed");
    // An order whose notes carry no donation type.
    let foreign = d.rz.order(10_000, &json!({"email": email, "name": "X"}));
    let paid = d.rz.pay(&foreign, 10_000, "card");
    d.post("verify/", &triple(&foreign, &paid), ip).await.assert_bad("Payment Verification Failed");
    // A path that is no Razorpay id never reaches Razorpay.
    let calls = d.rz.calls().len();
    d.post("verify/", &triple("../orders", &payment), ip).await.assert_bad("Payment Verification Failed");
    assert_eq!(d.rz.calls().len(), calls);
    d.rz.go_down();
    d.post("verify/", &triple(&order_id, &payment), ip).await.assert_bad("Payment Verification Failed");
    assert!(d.donations().await.is_empty() && d.donors().await.is_empty());
    d.finish().await;
}

#[tokio::test]
async fn a_known_donor_keeps_its_details_and_only_empty_ones_are_filled() {
    let Some(d) = Desk::start().await else { return };
    let email = d.email("known");
    let first = order(&d, &email, "100").await;
    let p1 = d.rz.pay(&first, 10_000, "card");
    d.post("verify/", &triple(&first, &p1), "198.51.100.4").await.ok();
    sqlx::query("UPDATE donor SET company = NULL WHERE email = ?").bind(&email).execute(d.pool()).await.unwrap();
    let mut form = donor_form(&email.to_uppercase(), &json!("250"));
    form["name"] = json!("Mallory");
    form["phone_number"] = json!("1111111111");
    form["company"] = json!("Acme");
    let res = d.post("order/", &form, "198.51.100.4").await;
    let second = res.ok()["id"].as_str().unwrap().to_owned();
    let p2 = d.rz.pay(&second, 25_000, "netbanking");
    let body = d.post("verify/", &triple(&second, &p2), "198.51.100.4").await.ok().clone();
    assert_eq!(
        (&body["Name"], &body["Company"]),
        (&json!("Mallory"), &json!("Acme")),
        "the receipt shows what its payer gave"
    );
    let donors = d.donors().await;
    assert_eq!(donors.len(), 1, "one donor per email, case aside");
    let (_, name, company, phone, ..) = &donors[0];
    assert_eq!((name.as_str(), company.as_deref(), phone.as_deref()), ("Asha Nair", Some("Acme"), Some("9876543210")));
    assert_eq!(d.donations().await.len(), 2);
    d.finish().await;
}

#[tokio::test]
async fn a_subscription_s_first_payment_is_recorded_at_its_paid_amount() {
    let Some(d) = Desk::start().await else { return };
    let email = d.email("sub");
    let mut form = donor_form(&email, &json!(500));
    form["donation_type"] = json!("yearly");
    let res = d.post("subscription/create/", &form, "198.51.100.5").await;
    let sub = res.ok()["subscription_id"].as_str().unwrap().to_owned();
    d.rz.set_status(&sub, "active");
    let payment = d.rz.pay(&sub, 49_900, "");
    let triple = json!({"razorpay_subscription_id": sub, "razorpay_payment_id": payment,
                        "razorpay_signature": sign(&format!("{payment}|{sub}"))});
    let body = d.post("subscription/verify/", &triple, "198.51.100.5").await.ok().clone();
    assert_eq!(
        (&body["Amount"], &body["subscription_id"], &body["Payment_method"], &body["Donation_Type"], &body["Status"]),
        (&json!(499.0), &json!(sub), &json!("N/A"), &json!("yearly"), &json!("active"))
    );
    let pdf = base64::engine::general_purpose::STANDARD.decode(body["invoice_pdf"].as_str().unwrap()).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("(\\(Yearly Recurring Donation\\))") && text.contains("(Recurring Sponsorship for Mulearn)"));
    assert_eq!(d.donations().await[0].1, "499.00", "the payment's amount, not the 500 asked");
    let id = donation_id(&d, &payment).await;
    assert_eq!(wait_receipts(&id).await[0][0][1], "recurring");
    let again = d.post("subscription/verify/", &triple, "198.51.100.5").await;
    assert_eq!(again.ok(), &body);
    assert_eq!(d.donations().await.len(), 1);

    let mut bad = triple.clone();
    bad["razorpay_signature"] = json!(sign(&format!("{sub}|{payment}")));
    d.post("subscription/verify/", &bad, "198.51.100.5").await.assert_bad("Subscription Payment Verification Failed");
    bad["razorpay_signature"] = json!("é".repeat(64));
    d.post("subscription/verify/", &bad, "198.51.100.5").await.assert_bad("Error verifying subscription.");
    let unknown = json!({"razorpay_subscription_id": "sub_none", "razorpay_payment_id": payment,
                         "razorpay_signature": sign(&format!("{payment}|sub_none"))});
    d.post("subscription/verify/", &unknown, "198.51.100.5").await.assert_bad("Error verifying subscription.");
    d.finish().await;
}
