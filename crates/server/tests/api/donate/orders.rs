//! `order/` and `subscription/create/`.

use axum::http::StatusCode;
use serde_json::json;

use super::{Desk, donor_form};

#[tokio::test]
async fn an_order_goes_to_razorpay_in_exact_paise_with_its_notes() {
    let Some(d) = Desk::start().await else { return };
    let email = d.email("order");
    let res = d.post("order/", &donor_form(&email, &json!("1.15")), "203.0.113.10").await;
    let order = res.ok();
    assert!(order["id"].as_str().unwrap().starts_with("order_"), "{order}");
    assert_eq!((&order["amount"], &order["status"]), (&json!(115), &json!("created")));
    let calls = d.rz.calls();
    assert_eq!(calls.len(), 1);
    let (call, body) = &calls[0];
    assert_eq!(call, "POST orders");
    assert_eq!(
        body,
        &json!({"amount": 115, "currency": "INR", "payment_capture": 1, "notes": {
            "email": email, "name": "Asha Nair", "phone_number": "9876543210", "company": "",
            "pan_number": "ABCDE1234F", "address": "12 MG Road, Kochi", "donation_type": "one-time",
            "is_organisation": "False", "amount": "1.15", "donation_name": "In memory"}})
    );
    assert_eq!(&order["notes"], &body["notes"], "Razorpay's order, verbatim");
    d.finish().await;
}

#[tokio::test]
async fn an_order_refuses_bad_forms_and_names_razorpay_s_failures() {
    let Some(d) = Desk::start().await else { return };
    let email = d.email("bad");
    let mut form = donor_form(&email, &json!("10"));
    form["name"] = json!("N".repeat(101));
    form["is_admin"] = json!(true);
    let res = d.post("order/", &form, "203.0.113.11").await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["message"], json!({"general": [], "is_admin": ["Unknown field."]}), "{}", res.json);
    form.as_object_mut().unwrap().remove("is_admin");
    let res = d.post("order/", &form, "203.0.113.11").await;
    assert_eq!(
        res.json["message"]["name"],
        json!(["Ensure this field has no more than 100 characters."]),
        "{}",
        res.json
    );
    let res = d.post("order/", &donor_form(&email, &json!("0.5")), "203.0.113.11").await;
    res.assert_bad("Order amount less than minimum amount allowed");
    d.rz.go_down();
    let res = d.post("order/", &donor_form(&email, &json!("10")), "203.0.113.11").await;
    res.assert_bad("Error creating order.");
    let res = d.post_raw("order/", "application/json", "{").await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(d.rz.calls().len(), 1, "only the refused order reached Razorpay before the outage");
    d.finish().await;
}

#[tokio::test]
async fn a_subscription_makes_a_plan_and_a_subscription() {
    let Some(d) = Desk::start().await else { return };
    let email = d.email("sub");
    let mut form = donor_form(&email, &json!(500));
    form["donation_type"] = json!("monthly");
    form["is_organisation"] = json!(true);
    form["company"] = json!("Acme");
    let res = d.post("subscription/create/", &form, "203.0.113.12").await;
    let body = res.ok().clone();
    let calls = d.rz.calls();
    let (plan, sub) = (&calls[0].1, &calls[1].1);
    assert_eq!((calls[0].0.as_str(), calls[1].0.as_str()), ("POST plans", "POST subscriptions"));
    assert_eq!(plan["item"]["name"], "µLearn Monthly Donation - ₹500");
    assert_eq!(
        (&plan["period"], &plan["item"]["amount"], &plan["notes"]["is_organisation"]),
        (&json!("monthly"), &json!(50_000), &json!("True"))
    );
    assert_eq!(
        (&sub["total_count"], &sub["notes"]["donation_type"], &sub["notes"]["amount"]),
        (&json!(12), &json!("monthly"), &json!("500.0"))
    );
    assert_eq!((&sub["notes"]["donor_email"], &sub["notes"]["donation_name"]), (&json!(email), &json!("In memory")));
    let id = body["subscription_id"].as_str().unwrap();
    assert_eq!(
        body,
        json!({"subscription_id": id, "plan_id": sub["plan_id"], "status": "created",
               "short_url": format!("https://rzp.io/i/{id}"), "amount": 50_000, "currency": "INR",
               "donation_type": "monthly"})
    );
    // A one-time subscription would have been a five-year yearly one.
    form["donation_type"] = json!("one-time");
    let res = d.post("subscription/create/", &form, "203.0.113.12").await;
    assert_eq!(res.json["message"]["donation_type"], json!(["\"one-time\" is not a valid choice."]));
    d.rz.go_down();
    form["donation_type"] = json!("yearly");
    d.post("subscription/create/", &form, "203.0.113.12").await.assert_bad("Error creating subscription.");
    assert_eq!(d.rz.calls().len(), 2);
    d.finish().await;
}
