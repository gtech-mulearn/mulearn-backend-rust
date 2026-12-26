//! `bank-transfer/`, and the per-client limits.

use std::time::Instant;

use axum::http::StatusCode;
use platform::throttle::Rate;
use serde_json::json;

use super::{Desk, RECEIPT, donor_form};
use crate::common::{assert_burst, worker_bodies};

#[tokio::test]
async fn a_bank_transfer_is_stored_pending_in_one_write() {
    let Some(d) = Desk::start().await else { return };
    let email = d.email("bank");
    let mut form = donor_form(&email, &json!("500000"));
    form.as_object_mut().unwrap().insert("reference_code".into(), json!(" UTR-1 "));
    form["proof_url"] = json!("https://drive.example.org/proof.pdf");
    form["donation_type"] = json!("yearly");
    let res = d.post("bank-transfer/", &form, "192.0.2.10").await;
    assert_eq!(
        res.ok(),
        &json!({"reference_code": "UTR-1", "amount": 500_000.0, "status": "PENDING_VERIFICATION",
                "message": "Bank transfer donation submitted for verification."})
    );
    assert_eq!(
        d.donations().await,
        [(None, "500000.00".into(), "yearly".into(), "PENDING_VERIFICATION".into(), false, Some("In memory".into()))]
    );
    let row: (String, Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT d.payment_method, d.reference_code, d.proof_url, d.order_id FROM donation d JOIN donor o ON o.id = d.donor_id
         WHERE o.email = ?",
    )
    .bind(&email)
    .fetch_one(d.pool())
    .await
    .unwrap();
    assert_eq!(
        row,
        ("bank_transfer".into(), Some("UTR-1".into()), Some("https://drive.example.org/proof.pdf".into()), None)
    );
    assert_eq!(d.rz.calls().len(), 0, "no Razorpay call");

    // A pledge with someone's email fills nothing they gave.
    let mut other = json!({"amount": 600_000, "name": "Mallory", "email": email, "pan_number": "ZZZZZ9999Z",
                           "reference_code": "UTR-2", "company": "Shell Co"});
    let res = d.post("bank-transfer/", &other, "192.0.2.10").await;
    res.ok();
    let donors = d.donors().await;
    assert_eq!(donors.len(), 1);
    let (_, name, company, _, pan, ..) = &donors[0];
    assert_eq!(
        (name.as_str(), company.as_deref(), pan.as_deref()),
        ("Asha Nair", Some("Shell Co"), Some("ABCDE1234F"))
    );
    other["amount"] = json!("499999.99");
    other["proof_url"] = json!("javascript:alert(1)");
    let res = d.post("bank-transfer/", &other, "192.0.2.10").await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["message"]["amount"], json!(["Bank transfer is only available for amounts >= ₹5,00,000"]));
    assert_eq!(res.json["message"]["proof_url"], json!(["Enter a valid URL."]));
    assert_eq!(d.donations().await.len(), 2);
    let mailed = worker_bodies(RECEIPT).await.iter().filter(|b| b[0][2] == json!(email)).count();
    assert_eq!(mailed, 0, "no mail for a pledge");
    d.finish().await;
}

#[tokio::test]
async fn each_route_limits_a_client_address() {
    let Some(d) = Desk::start().await else { return };
    // The owner's rates (B-Q8), pinned here rather than read from the crate.
    let rate = Rate::per_minute(5);
    let start = Instant::now();
    let mut served = 0;
    loop {
        let res = d.post("bank-transfer/", &json!({}), "192.0.2.77").await;
        if res.status == StatusCode::TOO_MANY_REQUESTS {
            break;
        }
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
        served += 1;
        assert!(served <= 50, "never limited");
    }
    assert_burst(rate, served, start.elapsed());
    assert_eq!(
        d.post("bank-transfer/", &json!({}), "192.0.2.78").await.status,
        StatusCode::BAD_REQUEST,
        "another client"
    );
    for (path, rate) in [
        ("order/", Rate::per_minute(10)),
        ("subscription/create/", Rate::per_minute(10)),
        ("verify/", Rate::per_minute(30)),
        ("subscription/verify/", Rate::per_minute(30)),
    ] {
        let start = Instant::now();
        let mut served = 0;
        while d.post(path, &json!({}), "192.0.2.79").await.status != StatusCode::TOO_MANY_REQUESTS {
            served += 1;
            assert!(served <= 100, "{path} never limited");
        }
        assert_burst(rate, served, start.elapsed());
    }
    assert_eq!(d.rz.calls().len(), 0);
    d.finish().await;
}
