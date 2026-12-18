//! `public/external/user/`: the card against SQL, every way to be not found,
//! and the per-client limit keyed on the proxy's address.

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::json;

use crate::common::{PUBLIC, TestApp, form_encode, pick, put_picture, request};

fn path(muid: &str) -> String {
    format!("public/external/user/?muid={}", form_encode(muid))
}

#[track_caller]
fn assert_missing(res: &crate::common::Res) {
    assert_eq!(res.status, StatusCode::NOT_FOUND, "{}", res.json);
    assert_eq!(
        res.json,
        // Django's get_failure_response(http_status_code=404): statusCode stays 400.
        json!({"hasError": true, "statusCode": 400, "message": {"general": ["User not found"]}, "response": {}})
    );
}

#[tokio::test]
async fn external_user_card() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    t.get("public/external/user/", None).await.assert_bad("muid parameter is required");
    t.get("public/external/user/?muid=", None).await.assert_bad("muid parameter is required");
    assert_missing(&t.get(&path("nobody-w1t@mulearn"), None).await);

    let private = pick(
        pool,
        "EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.is_public = 0)
        AND u.suspended_at IS NULL AND u.suspended_by IS NULL",
        0,
    )
    .await;
    assert_missing(&t.get(&path(&private.muid), None).await);
    let suspended = pick(
        pool,
        "u.suspended_at IS NOT NULL
        AND EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.is_public = 1)",
        0,
    )
    .await;
    assert_missing(&t.get(&path(&suspended.muid), None).await);

    let user =
        pick(pool, &format!("{PUBLIC} AND EXISTS (SELECT 1 FROM user_ig_link l WHERE l.user_id = u.id)"), 0).await;
    put_picture(&t.media, "profile", &user.id);
    let res = t.get(&path(&user.muid), None).await;
    let card = res.ok();
    let keys: Vec<&str> = card.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["full_name", "muid", "interest_groups", "organizations", "profile_pic", "karma"]);
    let (name, karma): (String, Option<i64>) = sqlx::query_as(
        "SELECT u.full_name, w.karma FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id WHERE u.id = ?",
    )
    .bind(&user.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!((&card["full_name"], &card["muid"], &card["karma"]), (&json!(name), &json!(user.muid), &json!(karma)));
    assert_eq!(card["profile_pic"], json!(format!("http://media.test/muback-media/user/profile/{}.png", user.id)));
    let igs: Vec<(String, String)> = sqlx::query_as(
        "SELECT ig.id, ig.name FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
         WHERE l.user_id = ? AND l.is_active = 1 ORDER BY l.id",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .unwrap();
    let igs: Vec<_> = igs.into_iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    assert_eq!(card["interest_groups"], json!(igs));
    let orgs: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT o.id, o.title, o.code, o.org_type FROM user_organization_link l
         JOIN organization o ON o.id = l.org_id WHERE l.user_id = ? ORDER BY l.id",
    )
    .bind(&user.id)
    .fetch_all(pool)
    .await
    .unwrap();
    let orgs: Vec<_> = orgs
        .into_iter()
        .map(|(id, title, code, ty)| json!({"id": id, "title": title, "code": code, "org_type": ty}))
        .collect();
    assert_eq!(card["organizations"], json!(orgs));
}

#[tokio::test]
async fn external_user_limit_per_client() {
    let Some(t) = TestApp::start().await else { return };
    let from = |chain: &str| {
        request("GET", "public/external/user/", None).header("x-forwarded-for", chain).body(Body::empty()).unwrap()
    };
    for i in 0..100 {
        // The client writes the first entry; only the proxy's last one counts.
        let res = t.call(from(&format!("10.9.{}.{}, 203.0.113.7", i / 200, i % 200))).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "request {i} counted, then answered");
    }
    let res = t.call(from("10.10.10.10, 203.0.113.7")).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(res.general(), Some("Rate limit exceeded. Maximum 100 requests per minute allowed."));
    assert_eq!(res.json["statusCode"], 429);
    assert!(res.headers.contains_key("retry-after"));
    let other = t.call(from("203.0.113.8")).await;
    assert_eq!(other.status, StatusCode::BAD_REQUEST, "another client has its own count");
}
