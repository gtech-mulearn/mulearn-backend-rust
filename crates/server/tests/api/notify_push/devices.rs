//! Registering, moving, capping and dropping device tokens, and "opened".

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{DEVICELESS, PUSH, fcm, forget, forget_tokens};
use crate::common::{Pending, pick, token};

/// A device row: owner, active, failures, version and zone.
type Device = (String, bool, i32, Option<String>, Option<String>);

async fn device(pool: &sqlx::MySqlPool, token: &str) -> Option<Device> {
    sqlx::query_as(
        "SELECT user_id, is_active, failure_count, app_version, timezone FROM user_push_device WHERE token = ?",
    )
    .bind(token)
    .fetch_optional(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn tokens_are_checked_registered_and_moved() {
    let _push = PUSH.lock().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let t = p.start().await;
    forget_tokens(&t.pool).await;
    let (a, b) = (pick(&t.pool, DEVICELESS, 0).await, pick(&t.pool, DEVICELESS, 1).await);
    forget(&t.pool, &[&a, &b]).await;
    let (ta, tb) = (token(&a), token(&b));
    let reg = |tok: &str, body: Value| {
        let tok = tok.to_owned();
        let t = &t;
        async move { t.json("POST", "push/devices/", Some(&tok), &body).await }
    };

    let anon = t.json("POST", "push/devices/", None, &json!({})).await;
    assert_eq!((anon.status, &anon.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)));
    for (body, message) in [
        (json!({}), "A device token is required."),
        (json!({"token": "   "}), "A device token is required."),
        (json!({"token": 12}), "A device token is required."),
        (json!({"token": "x".repeat(256)}), "A device token is required."),
        (json!({"token": "not a token"}), "This is not a device token."),
        (json!({"token": fcm("p"), "platform": "symbian"}), "platform must be one of ['android', 'ios', 'web']."),
        (json!({"token": fcm("p"), "platform": "ios", "app_version": 3}), "app_version must be text."),
    ] {
        reg(&ta, body).await.assert_bad(message);
    }

    let one = fcm("one");
    let res = reg(
        &ta,
        json!({"token": format!(" {one} "), "platform": " Android ", "app_version": "1.3.3-build.777777777777",
                              "timezone": "Mars/Base"}),
    )
    .await;
    assert_eq!(res.ok(), &json!({"registered": true}));
    assert_eq!(
        device(&t.pool, &one).await,
        Some((a.id.clone(), true, 0, Some("1.3.3-build.77777777".to_owned()), None)),
        "the version is cut to 20 and a bad zone is dropped"
    );
    reg(&ta, json!({"token": one, "platform": "android", "timezone": "Asia/Kolkata"})).await.ok();
    assert_eq!(device(&t.pool, &one).await.unwrap().4.as_deref(), Some("Asia/Kolkata"));

    sqlx::query("UPDATE user_push_device SET is_active = 0, failure_count = 7 WHERE token = ?")
        .bind(&one)
        .execute(&t.pool)
        .await
        .unwrap();
    reg(&tb, json!({"token": one, "platform": "ios"})).await.ok();
    let moved = device(&t.pool, &one).await.unwrap();
    assert_eq!((moved.0, moved.1, moved.2), (b.id.clone(), true, 0), "the last registrant owns it, revived");
    assert_eq!(moved.4.as_deref(), Some("Asia/Kolkata"), "a missing zone keeps the old one");

    let unregister = t.json("DELETE", "push/devices/", Some(&ta), &json!({"token": one})).await;
    assert_eq!(unregister.ok(), &json!({"unregistered": true}));
    assert!(device(&t.pool, &one).await.unwrap().1, "only the owner can drop a token");
    t.json("DELETE", &format!("push/devices/?token={one}"), Some(&tb), &json!({})).await.ok();
    assert!(!device(&t.pool, &one).await.unwrap().1);
    t.json("DELETE", "push/devices/", Some(&tb), &json!({})).await.assert_bad("A device token is required.");
    forget(&t.pool, &[&a, &b]).await;
}

#[tokio::test]
async fn an_account_keeps_ten_devices_and_thirty_registrations_an_hour() {
    let _push = PUSH.lock().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let t = p.start().await;
    forget_tokens(&t.pool).await;
    let a = pick(&t.pool, DEVICELESS, 2).await;
    forget(&t.pool, &[&a]).await;
    let ta = token(&a);
    for n in 0..12 {
        let res = t
            .json("POST", "push/devices/", Some(&ta), &json!({"token": fcm(&format!("cap{n:02}")), "platform": "web"}))
            .await;
        res.ok();
    }
    let active: Vec<String> =
        sqlx::query_scalar("SELECT token FROM user_push_device WHERE user_id = ? AND is_active = 1 ORDER BY token")
            .bind(&a.id)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(active.len(), 10, "W2-NTF-22");
    assert!(active.contains(&fcm("cap11")), "the newest stays");

    for n in 12..30 {
        t.json("POST", "push/devices/", Some(&ta), &json!({"token": fcm(&format!("cap{n:02}")), "platform": "web"}))
            .await
            .ok();
    }
    let res = t.json("POST", "push/devices/", Some(&ta), &json!({"token": fcm("cap30"), "platform": "web"})).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS, "{}", res.json);
    assert!(device(&t.pool, &fcm("cap30")).await.is_none());
    forget(&t.pool, &[&a]).await;
}

#[tokio::test]
async fn opened_marks_only_the_callers_delivery() {
    let _push = PUSH.lock().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let t = p.start().await;
    forget_tokens(&t.pool).await;
    let (a, b) = (pick(&t.pool, DEVICELESS, 3).await, pick(&t.pool, DEVICELESS, 4).await);
    forget(&t.pool, &[&a, &b]).await;
    for user in [&a, &b] {
        sqlx::query(
            "INSERT INTO push_delivery_log (id, user_id, source, kind, dedupe_key, status, title, body, created_at)
             VALUES (UUID(), ?, 'event', 'KARMA_AWARDED', 'k:1', 'sent', 't', 'b', UTC_TIMESTAMP(6))",
        )
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    }
    let ta = token(&a);
    t.json("POST", "push/opened/", Some(&ta), &json!({})).await.assert_bad("dedupe_key is required.");
    assert_eq!(t.json("POST", "push/opened/", Some(&ta), &json!({"dedupe_key": " k:1 "})).await.ok(), &json!({}));
    let opened: Vec<(String, bool)> =
        sqlx::query_as("SELECT user_id, opened_at IS NOT NULL FROM push_delivery_log WHERE user_id IN (?, ?)")
            .bind(&a.id)
            .bind(&b.id)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert!(opened.contains(&(a.id.clone(), true)) && opened.contains(&(b.id.clone(), false)));
    forget(&t.pool, &[&a, &b]).await;
}
