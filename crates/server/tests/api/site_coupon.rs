//! `dashboard/coupon/verify-coupon/`: Django's answers (the raw success
//! shape included) and the per-client and per-code limits.

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::json;

use crate::common::{TestApp, pick, request};

fn post(ip: &str, content_type: &str, body: &str) -> axum::http::Request<Body> {
    request("POST", "dashboard/coupon/verify-coupon/", None)
        .header("x-forwarded-for", ip)
        .header("content-type", content_type)
        .body(Body::from(body.to_owned()))
        .unwrap()
}

#[tokio::test]
async fn coupon_answers() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let owner = pick(pool, "u.suspended_at IS NULL", 3).await;
    sqlx::query(
        "INSERT INTO user_coupon_link (id, user_id, coupon, type, created_by, created_at)
         VALUES ('w1t-coupon', ?, 'W1TCOUPON', 'test', ?, UTC_TIMESTAMP())",
    )
    .bind(&owner.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    // Each request from its own client, so the per-client limit stays out of the way.
    let mut n = 0;
    let mut call = |ct: &'static str, body: &'static str| {
        n += 1;
        let req = post(&format!("192.0.2.{n}"), ct, body);
        t.call(req)
    };
    let json_ct = "application/json";
    call(json_ct, "").await.assert_bad("Coupon code is required");
    call(json_ct, r#"{"code": ""}"#).await.assert_bad("Coupon code is required");
    call(json_ct, r#"{"code": 0}"#).await.assert_bad("Coupon code is required");
    call(json_ct, "[1]").await.assert_bad("Coupon code is required");
    call(json_ct, r#"{"code": "NOPE-W1T"}"#).await.assert_bad("Coupon is invalid");
    call(json_ct, r#"{"code": ["W1TCOUPON"]}"#).await.assert_bad("Coupon is invalid");
    let ok = call(json_ct, r#"{"code": "W1TCOUPON"}"#).await;
    let lower = call("application/x-www-form-urlencoded", "code=x&code=w1tcoupon").await;
    sqlx::query("DELETE FROM user_coupon_link WHERE id = 'w1t-coupon'").execute(pool).await.unwrap();

    assert_eq!(ok.status, StatusCode::OK);
    assert_eq!(
        std::str::from_utf8(&ok.bytes).unwrap(),
        r#"{"discount_type":"percentage","discount_value":100,"ticket":["bb3a795e-060d-4f6d-9bc7-107632589c35"]}"#
    );
    assert_eq!(lower.status, StatusCode::OK, "the last form value, matched ignoring case: {}", lower.json);
    let get = t.get("dashboard/coupon/verify-coupon/", None).await;
    assert_eq!(get.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn coupon_limits() {
    let Some(t) = TestApp::start().await else { return };
    let body = r#"{"code": "NOPE-W1T"}"#;
    for _ in 0..10 {
        assert_eq!(t.call(post("198.51.100.20", "application/json", body)).await.status, StatusCode::BAD_REQUEST);
    }
    let res = t.call(post("198.51.100.20", "application/json", body)).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS, "11th from one client");
    assert!(res.general().unwrap().starts_with("Request was throttled."));

    // The same code from many clients: the code's own limit.
    let mut statuses = Vec::new();
    for i in 0..11 {
        let req = request("POST", "dashboard/coupon/verify-coupon/", None)
            .header("x-forwarded-for", format!("203.0.113.{}", 100 + i))
            .header("content-type", "application/json")
            .body(Body::from(json!({"code": if i % 2 == 0 { "Guess-W1T" } else { "GUESS-w1t" }}).to_string()))
            .unwrap();
        statuses.push(t.call(req).await.status);
    }
    assert!(statuses[..10].iter().all(|s| *s == StatusCode::BAD_REQUEST), "{statuses:?}");
    assert_eq!(statuses[10], StatusCode::TOO_MANY_REQUESTS, "11th try of one code, case ignored");
}
