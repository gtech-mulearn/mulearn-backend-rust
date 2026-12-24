//! `email-verification/status/` and proving the account's own address with
//! `verify/request/` and `verify/confirm/`.

use axum::http::StatusCode;
use email_verification::PER_USER;
use email_verification::address;
use email_verification::codes::{RESEND_AFTER, TTL};
use email_verification::errors::Code;
use serde_json::json;

use super::{V, delete, fresh_email, mailed_code, proof, refused, restore, save, set_user, wrong};
use crate::common::{Pending, TestApp, token};
use crate::users::{bare, lock};

fn cooldown(user_id: &str) -> String {
    format!("mulearn-rs:emailcode:cooldown:account:{user_id}")
}

#[tokio::test]
async fn an_account_proves_its_current_address() {
    let Some(t) = TestApp::start().await else { return };
    let _guard = lock().await;
    let user = bare(&t.pool, 29).await;
    let saved = save(&t.pool, &user.id).await;
    let email = fresh_email("account");
    set_user(&t.pool, &user.id, &email.to_uppercase(), None, None).await;
    let tok = token(&user);

    let status = t.get(&format!("{V}/status/"), Some(&tok)).await;
    assert_eq!(
        status.ok(),
        &json!({"email": email.to_uppercase(), "verified": false, "verified_at": null, "via": null, "has_password": false})
    );
    let sent = t.json("POST", &format!("{V}/verify/request/"), Some(&tok), &json!({})).await;
    assert_eq!(sent.ok(), &json!({"expires_in": TTL, "resend_after": RESEND_AFTER, "sent_to": address::mask(&email)}));
    let code = mailed_code(&email, "account").await;
    let res = t.json("POST", &format!("{V}/verify/confirm/"), Some(&tok), &json!({"code": wrong(&code)})).await;
    refused(&res, Code::InvalidCode);

    let done = t.json("POST", &format!("{V}/verify/confirm/"), Some(&tok), &json!({"code": code})).await;
    let at = done.ok()["verified_at"].as_str().unwrap().to_owned();
    assert_eq!(done.ok()["verified"], true);
    assert!(at.ends_with('Z'), "{at}");
    assert_eq!(proof(&t.pool, &user.id).await, (email.to_uppercase(), true, Some("account".into())));
    let status = t.get(&format!("{V}/status/"), Some(&tok)).await;
    assert_eq!(
        (&status.ok()["verified"], &status.ok()["via"], &status.ok()["verified_at"]),
        (&json!(true), &json!("account"), &json!(at))
    );
    let again = t.json("POST", &format!("{V}/verify/request/"), Some(&tok), &json!({})).await;
    assert_eq!(again.ok(), &json!({"already_verified": true}));

    restore(&t.pool, &user.id, &saved).await;
    delete(&[cooldown(&user.id)]).await;
}

#[tokio::test]
async fn a_code_for_an_address_since_replaced_proves_nothing() {
    let Some(t) = TestApp::start().await else { return };
    let _guard = lock().await;
    let user = bare(&t.pool, 29).await;
    let saved = save(&t.pool, &user.id).await;
    let email = fresh_email("before");
    set_user(&t.pool, &user.id, &email, None, Some("pbkdf2_sha256$1$s$x")).await;
    let tok = token(&user);
    assert_eq!(t.get(&format!("{V}/status/"), Some(&tok)).await.ok()["has_password"], true);
    t.json("POST", &format!("{V}/verify/request/"), Some(&tok), &json!({})).await.ok();
    let code = mailed_code(&email, "account").await;
    set_user(&t.pool, &user.id, &fresh_email("after"), None, None).await;
    let res = t.json("POST", &format!("{V}/verify/confirm/"), Some(&tok), &json!({"code": code})).await;
    refused(&res, Code::CodeExpired);
    assert!(!proof(&t.pool, &user.id).await.1);

    restore(&t.pool, &user.id, &saved).await;
    delete(&[cooldown(&user.id)]).await;
}

#[tokio::test]
async fn the_account_routes_need_a_login_and_count_each_user() {
    let Some(p) = Pending::new(&[]).await else { return };
    let t = p.start().await;
    let routes = ["status/", "verify/request/", "verify/confirm/", "change/request/", "change/confirm/"];
    for route in routes {
        let path = format!("{V}/{route}");
        let res =
            if route == "status/" { t.get(&path, None).await } else { t.json("POST", &path, None, &json!({})).await };
        assert_eq!((res.status, &res.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)), "{route}");
    }
    let _guard = lock().await;
    let user = bare(&t.pool, 29).await;
    let tok = token(&user);
    for _ in 0..PER_USER.limit {
        refused(
            &t.json("POST", &format!("{V}/verify/confirm/"), Some(&tok), &json!({"code": "1"})).await,
            Code::CodeExpired,
        );
    }
    for route in ["verify/request/", "verify/confirm/", "change/request/", "change/confirm/"] {
        refused(&t.json("POST", &format!("{V}/{route}"), Some(&tok), &json!({})).await, Code::CodeRateLimited);
    }
    t.get(&format!("{V}/status/"), Some(&tok)).await.ok();

    // An unknown account is refused before the route runs; one suspended
    // while its state is still cached as active reaches the route, which
    // reads the row again.
    let missing = crate::common::Fixture { id: uuid::Uuid::new_v4().to_string(), muid: "nobody".into() };
    let unknown = t.get(&format!("{V}/status/"), Some(&token(&missing))).await;
    assert_eq!((unknown.status, &unknown.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)));
    let suspend = |on: bool| {
        sqlx::query("UPDATE `user` SET suspended_at = IF(?, UTC_TIMESTAMP(), NULL) WHERE id = ?")
            .bind(on)
            .bind(&user.id)
    };
    suspend(true).execute(&t.pool).await.unwrap();
    let gone = t.get(&format!("{V}/status/"), Some(&tok)).await;
    suspend(false).execute(&t.pool).await.unwrap();
    refused(&gone, Code::UserNotFound);
}
