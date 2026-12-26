use serde_json::{Value, json};

use super::*;

fn body(v: &Value) -> Body {
    Body::from_json(v.as_object().unwrap().clone())
}

fn errors(r: Result<impl std::fmt::Debug, Errors>) -> Value {
    Value::Object(r.unwrap_err().0)
}

fn order() -> Value {
    json!({"amount": "1.15", "name": " Asha ", "email": "asha@example.org"})
}

#[test]
fn an_order_takes_django_s_defaults() {
    let p = payment(&body(&order()), false).unwrap();
    assert_eq!((p.paise, p.currency.as_str(), p.donation_type), (115, "INR", "one-time"));
    assert_eq!((p.donor.name.as_str(), p.donor.is_organisation, p.donation_name.as_str()), ("Asha", false, ""));
    let mut full = order();
    for (k, v) in [
        ("currency", json!("USD")),
        ("donation_name", json!("")),
        ("phone_number", json!("")),
        ("company", json!("Acme")),
        ("donation_type", json!("yearly")),
        ("is_organisation", json!("true")),
        ("amount", json!(250)),
    ] {
        full[k] = v;
    }
    let p = payment(&body(&full), false).unwrap();
    assert_eq!(
        (p.paise, p.currency.as_str(), p.donation_type, p.donor.is_organisation),
        (25_000, "USD", "yearly", true)
    );
}

#[test]
fn field_errors_come_in_the_serializer_s_order() {
    let bad = json!({"is_organisation": "maybe", "donation_type": "weekly", "company": "C".repeat(101),
        "email": "nope", "name": "N".repeat(101), "currency": "", "amount": "1.001"});
    let e = errors(payment(&body(&bad), false));
    let keys: Vec<&str> = e.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["amount", "currency", "name", "email", "company", "donation_type", "is_organisation"]);
    assert_eq!(e["amount"], json!(["Ensure that there are no more than 2 decimal places."]));
    assert_eq!(e["currency"], json!(["This field may not be blank."]));
    assert_eq!(e["name"], json!(["Ensure this field has no more than 100 characters."]));
    assert_eq!(e["email"], json!(["Enter a valid email address."]));
    assert_eq!(e["donation_type"], json!(["\"weekly\" is not a valid choice."]));
    assert_eq!(e["is_organisation"], json!(["Must be a valid boolean."]));
    let e = errors(payment(&body(&json!({})), false));
    assert_eq!((&e["amount"], &e["name"], &e["email"]), (&json!([REQUIRED]), &json!([REQUIRED]), &json!([REQUIRED])));
    let e = errors(payment(
        &body(&json!({"amount": null, "name": null, "email": "a@b.org", "donation_type": null})),
        false,
    ));
    assert_eq!((&e["amount"], &e["name"], &e["donation_type"]), (&json!([NULL]), &json!([NULL]), &json!([NULL])));
    let e = errors(payment(
        &body(&json!({"amount": true, "name": "a", "email": format!("{}@b.org", "a".repeat(200))})),
        false,
    ));
    assert_eq!(e["amount"], json!(["A valid number is required."]));
    assert_eq!(e["email"], json!(["Ensure this field has no more than 200 characters."]));
}

#[test]
fn unknown_fields_are_refused_alone() {
    let mut b = order();
    b["is_admin"] = json!(true);
    b["amount"] = json!("x");
    assert_eq!(errors(payment(&body(&b), false)), json!({"is_admin": ["Unknown field."]}));
    let mut b = order();
    b["currency"] = json!("INR");
    b["reference_code"] = json!("R");
    assert_eq!(errors(bank(&body(&b))), json!({"currency": ["Unknown field."]}), "a bank transfer has no currency");
}

#[test]
fn a_subscription_is_monthly_or_yearly() {
    let e = errors(payment(&body(&order()), true));
    assert_eq!(e["donation_type"], json!([REQUIRED]));
    let mut b = order();
    b["donation_type"] = json!("one-time");
    assert_eq!(errors(payment(&body(&b), true))["donation_type"], json!(["\"one-time\" is not a valid choice."]));
    b["donation_type"] = json!("monthly");
    assert_eq!(payment(&body(&b), true).unwrap().donation_type, "monthly");
}

#[test]
fn a_bank_transfer_needs_five_lakh_a_reference_and_a_web_link() {
    let mut b = json!({"amount": "499999.99", "name": "A", "email": "a@b.org", "proof_url": "ftp://x"});
    let e = errors(bank(&body(&b)));
    assert_eq!(e["amount"], json!([BANK_SMALL]));
    assert_eq!(e["proof_url"], json!([INVALID_URL]));
    assert_eq!(e["reference_code"], json!([REQUIRED]));
    b["amount"] = json!(500_000);
    b["proof_url"] = json!("");
    b["reference_code"] = json!(" UTR123 ");
    let ok = bank(&body(&b)).unwrap();
    assert_eq!((ok.paise, ok.reference_code.as_str(), ok.proof_url.as_deref()), (BANK_MIN, "UTR123", Some("")));
    b["proof_url"] = json!("https://drive.example.org/p.pdf");
    b["reference_code"] = json!("R".repeat(51));
    let e = errors(bank(&body(&b)));
    assert_eq!(e["reference_code"], json!(["Ensure this field has no more than 50 characters."]));
    b["amount"] = json!("abc");
    assert_eq!(errors(bank(&body(&b)))["amount"], json!(["A valid number is required."]), "one error, not two");
    b.as_object_mut().unwrap().remove("proof_url");
    b["amount"] = json!("600000");
    b["reference_code"] = json!("R");
    assert_eq!(bank(&body(&b)).unwrap().proof_url, None);
}

#[test]
fn the_address_may_fill_a_text_column() {
    let mut b = order();
    b["address"] = json!("a".repeat(ADDRESS_MAX));
    assert!(payment(&body(&b), false).is_ok());
    b["address"] = json!("a".repeat(ADDRESS_MAX + 1));
    assert_eq!(
        errors(payment(&body(&b), false))["address"],
        json!(["Ensure this field has no more than 16383 characters."])
    );
}
