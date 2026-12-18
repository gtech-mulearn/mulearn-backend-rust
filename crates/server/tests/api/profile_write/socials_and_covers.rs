//! Socials award and take back karma; cover pictures are validated,
//! replaced, and refused when too large.

use axum::body::Body;
use serde_json::{Value, json};

use super::P;
use crate::common::{Fixture, PNG, PUBLIC, TestApp, pick, request, token};

async fn wallet(t: &TestApp, user: &Fixture) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT CAST(karma AS SIGNED) FROM wallet WHERE user_id = ?")
        .bind(&user.id)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn socials_award_and_take_back_karma() {
    let Some(t) = TestApp::start().await else { return };
    let user =
        pick(&t.pool, &format!("{PUBLIC} AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)"), 503).await;
    let tok = token(&user);
    let path = format!("{P}/socials/edit/");

    t.json("PUT", &path, Some(&tok), &json!({"github": "", "medium": null})).await.ok();
    let before = wallet(&t, &user).await;
    let set = t.json("PUT", &path, Some(&tok), &json!({"github": " rust-it "})).await;
    assert_eq!(set.general(), Some("Socials Updated"));
    assert_eq!(wallet(&t, &user).await, before + 20);
    let log: String = sqlx::query_scalar(
        "SELECT k.id FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
         WHERE k.user_id = ? AND t.hashtag = '#social_github'",
    )
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    t.upstream.wait_for_hook(&format!("karma-info<|=|>update<|=|>{log}")).await;
    assert_eq!(t.get(&format!("{P}/socials/"), Some(&tok)).await.ok()["github"], "rust-it");

    // Changing a filled account is not a new award; clearing it takes the karma back.
    t.json("PUT", &path, Some(&tok), &json!({"github": "rust-it-2"})).await.ok();
    assert_eq!(wallet(&t, &user).await, before + 20);
    t.json("PUT", &path, Some(&tok), &json!({"github": ""})).await.ok();
    assert_eq!(wallet(&t, &user).await, before);

    let long = t.json("PUT", &path, Some(&tok), &json!({"github": "x".repeat(61), "linkedin": "y".repeat(255)})).await;
    assert_eq!(long.status, 400);
    assert!(long.response()["github"].is_array() && long.response()["linkedin"].is_null(), "{}", long.json);

    let fresh =
        pick(&t.pool, "u.suspended_at IS NULL AND NOT EXISTS (SELECT 1 FROM socials s WHERE s.user_id = u.id)", 0)
            .await;
    assert_eq!(t.get(&format!("{P}/socials/"), Some(&token(&fresh))).await.ok()["github"], "", "no row: empty strings");
    t.json("PUT", &path, Some(&token(&fresh)), &json!({"behance": "me"})).await.ok();
    assert_eq!(t.get(&format!("{P}/socials/"), Some(&token(&fresh))).await.ok()["behance"], "me");
}

fn multipart(name: &str, filename: Option<&str>, content_type: &str, data: &[u8]) -> (String, Vec<u8>) {
    let boundary = "mulearn-rs-boundary";
    let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"").into_bytes();
    if let Some(f) = filename {
        body.extend(format!("; filename=\"{f}\"").bytes());
    }
    body.extend(format!("\r\nContent-Type: {content_type}\r\n\r\n").bytes());
    body.extend(data);
    body.extend(format!("\r\n--{boundary}--\r\n").bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[tokio::test]
async fn cover_pictures_are_validated_and_replaced() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 505).await;
    let tok = token(&user);
    let path = format!("{P}/cover-pic/");
    let upload = |ct: String, body: Vec<u8>| {
        request("POST", &path, Some(&tok)).header("content-type", ct).body(Body::from(body)).unwrap()
    };

    t.json("POST", &path, Some(&tok), &json!({})).await.assert_bad("No cover image provided");
    let (ct, body) = multipart("other", Some("a.png"), "image/png", PNG);
    t.call(upload(ct, body)).await.assert_bad("No cover image provided");
    let (ct, body) = multipart("cover", Some("a.txt"), "text/plain", b"hello");
    t.call(upload(ct, body)).await.assert_bad("Expected an image file");
    let (ct, body) = multipart("cover", Some("a.png"), "image/png", b"not really a png");
    t.call(upload(ct, body)).await.assert_bad("Expected an image file");

    let (ct, body) = multipart("cover", Some("a.png"), "image/png", PNG);
    let url = format!("http://media.test/muback-media/user/cover/{}.png", user.id);
    assert_eq!(t.call(upload(ct.clone(), body.clone())).await.ok()["cover_pic"], url);
    assert_eq!(std::fs::read(t.media.join(format!("user/cover/{}.png", user.id))).unwrap(), PNG);
    assert_eq!(t.call(upload(ct, body)).await.ok()["cover_pic"], url, "a second upload replaces the file");
    assert_eq!(t.get(&path, Some(&tok)).await.ok()["cover_pic"], url);

    let removed = t.call(request("DELETE", &path, Some(&tok)).body(Body::empty()).unwrap()).await;
    assert_eq!(removed.general(), Some("Cover image removed successfully"));
    t.call(request("DELETE", &path, Some(&tok)).body(Body::empty()).unwrap()).await.assert_bad("No cover image found");
    assert_eq!(t.get(&path, Some(&tok)).await.ok()["cover_pic"], Value::Null);
}

#[tokio::test]
async fn oversized_covers_are_refused() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 507).await;
    let mut big = PNG.to_vec();
    big.resize(5 * 1024 * 1024 + 1, 0);
    let (ct, body) = multipart("cover", Some("big.png"), "image/png", &big);
    let req = request("POST", &format!("{P}/cover-pic/"), Some(&token(&user)))
        .header("content-type", ct)
        .body(Body::from(body))
        .unwrap();
    t.call(req).await.assert_bad("Cover image must be under 5 MB");
    for (name, bytes) in
        [("a.jpg", &b"\xFF\xD8\xFFjpeg"[..]), ("a.gif", b"GIF89a.."), ("a.webp", b"RIFF\0\0\0\0WEBPVP8 ")]
    {
        let (ct, body) = multipart("cover", Some(name), "image/x", bytes);
        let req = request("POST", &format!("{P}/cover-pic/"), Some(&token(&user)))
            .header("content-type", ct)
            .body(Body::from(body))
            .unwrap();
        t.call(req).await.ok();
    }
}
