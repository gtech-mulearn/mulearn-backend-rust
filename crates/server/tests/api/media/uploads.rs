//! `POST media/uploads/`: grants the worker accepts, Django's refusals and
//! key order, the upload rules, the user lock, the quota (W5-MDA-5) and a
//! body that is not an object (W5-MDA-2).

use axum::http::StatusCode;
use platform::media_attach::{IG_COVER, USER_COVER};
use platform::media_worker::TOO_MANY;
use serde_json::{Value, json};

use super::harness::{DEAD_WORKER, asset, drop_with_media, read_grant};
use crate::common::{Fixture, TestApp, adding_accounts, grant, json_request, seeded_ig, throwaway, token};

const PATH: &str = "media/uploads/";

fn one(purpose: &str) -> Value {
    json!({"purpose": purpose, "content_type": "image/png", "size_bytes": 1000})
}

async fn post(t: &TestApp, user: &Fixture, body: &Value) -> crate::common::Res {
    t.json("POST", PATH, Some(&token(user)), body).await
}

#[tokio::test]
async fn one_file_gets_a_grant_the_worker_accepts() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-one").await;
    grant(&t.pool, &user, "Admins", true, true).await;
    let res = post(&t, &user, &one("ig_cover")).await;
    let r = res.ok().clone();
    let keys: Vec<&str> = r.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["uploads", "media_id", "upload_id", "upload_url", "upload_token", "expires_in", "max_bytes"]);
    assert_eq!(r["uploads"].as_array().unwrap().len(), 1);
    for k in &keys[1..] {
        assert_eq!(r[k], r["uploads"][0][k], "{k}");
    }
    let (media_id, upload_id) = (r["media_id"].as_str().unwrap(), r["upload_id"].as_str().unwrap());
    assert_eq!(r["upload_url"], format!("{DEAD_WORKER}/v1/uploads/{upload_id}"));
    assert_eq!((r["expires_in"].as_i64(), r["max_bytes"].as_u64()), (Some(300), Some(5_242_880)));
    let g = read_grant(r["upload_token"].as_str().unwrap()).expect("the worker accepts the grant");
    assert_eq!((g.sub.as_str(), g.jti.as_str(), g.media_id.as_str()), (user.id.as_str(), upload_id, media_id));
    assert_eq!((g.purpose.as_str(), g.max_bytes, g.max_dim), ("ig_cover", 5_242_880, 2000));
    assert!(g.storage_key.starts_with("interest_group/cover/"), "{}", g.storage_key);
    let row: (String, String, String, String, String, String, i64) = sqlx::query_as(
        "SELECT upload_id, owner_id, created_by, storage_key, CAST(status AS CHAR), CAST(visibility AS CHAR),
                TIMESTAMPDIFF(SECOND, UTC_TIMESTAMP(6), expires_at)
         FROM media_asset WHERE id = ?",
    )
    .bind(media_id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!((row.0.as_str(), row.1.as_str(), row.2.as_str()), (upload_id, user.id.as_str(), user.id.as_str()));
    assert_eq!((row.3.as_str(), row.4.as_str(), row.5.as_str()), (g.storage_key.as_str(), "PENDING", "PUBLIC"));
    assert!((890..=900).contains(&row.6), "expires in 15 minutes: {}", row.6);

    let listed =
        post(&t, &user, &json!({"purpose": "ig_icon", "files": [{"content_type": "image/webp", "size_bytes": 9}]}))
            .await;
    let keys: Vec<String> = listed.ok().as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["uploads"], "a files body gets the list only");
    let icon = read_grant(listed.ok()["uploads"][0]["upload_token"].as_str().unwrap()).unwrap();
    assert_eq!((icon.purpose.as_str(), icon.max_dim), ("ig_icon", 512));
    drop_with_media(&t.pool, &user).await;
}

#[tokio::test]
async fn refusals_keep_djangos_texts_and_order() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-bad").await;
    grant(&t.pool, &user, "Admins", true, true).await;
    let bad = |body: Value, text: &'static str| {
        let (t, user) = (&t, &user);
        async move { post(t, user, &body).await.assert_bad(text) }
    };
    bad(json!({}), "Unknown purpose").await;
    bad(json!({"purpose": "User_cover"}), "Unknown purpose").await;
    bad(json!([1, 2]), "Unknown purpose").await;
    bad(json!({"purpose": "ig_cover", "target_id": 5}), "Invalid target_id").await;
    bad(json!({"purpose": "ig_cover", "target_id": "x".repeat(65)}), "Invalid target_id").await;
    bad(json!({"purpose": "ig_cover", "files": []}), "At least one file is required").await;
    bad(json!({"purpose": "ig_cover", "files": null}), "At least one file is required").await;
    let png = json!({"content_type": "image/png", "size_bytes": 10});
    bad(json!({"purpose": "ig_cover", "files": [png, png]}), "At most 1 image(s) allowed for ig_cover").await;
    bad(json!({"purpose": "ig_cover"}), "File 1: only JPEG, PNG or WebP images are allowed").await;
    let gif = json!({"purpose": "ig_cover", "content_type": "image/gif", "size_bytes": 10});
    bad(gif, "File 1: only JPEG, PNG or WebP images are allowed").await;
    let zero = json!({"purpose": "ig_cover", "content_type": "image/png", "size_bytes": 0});
    bad(zero, "File 1: size_bytes must be a positive whole number").await;
    let big = json!({"purpose": "ig_cover", "content_type": "image/png", "size_bytes": 5_242_881});
    bad(big, "File 1: larger than 5.0 MB").await;
    let form = crate::common::request("POST", PATH, Some(&token(&user)))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(axum::body::Body::from("purpose=ig_icon&content_type=image/png&size_bytes=10"))
        .unwrap();
    t.call(form).await.assert_bad("File 1: size_bytes must be a positive whole number");
    let anonymous = t.json("POST", PATH, None, &one("ig_cover")).await;
    assert_eq!((anonymous.status, &anonymous.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)));
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM media_asset WHERE created_by = ?")
        .bind(&user.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "no refusal writes a row");
    drop_with_media(&t.pool, &user).await;
}

#[tokio::test]
async fn each_purpose_has_its_upload_rule() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let (plain, lead, company) =
        (throwaway(&t.pool, "mda-pl").await, throwaway(&t.pool, "mda-ld").await, throwaway(&t.pool, "mda-co").await);
    let (ig, code) = seeded_ig(&t.pool, 0).await;
    let (other_ig, _) = seeded_ig(&t.pool, 1).await;
    grant(&t.pool, &lead, &format!("{code} IGLead"), true, true).await;
    grant(&t.pool, &company, "Company", true, true).await;
    let refused = |r: crate::common::Res| {
        assert_eq!((r.status, &r.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(403)), "{}", r.json);
        assert_eq!(r.general(), Some("You do not have permission to upload this image"));
    };
    let with_target = |purpose: &str, target: &str| json!({"purpose": purpose, "target_id": target, "content_type": "image/jpeg", "size_bytes": 5});
    refused(post(&t, &plain, &one("ig_cover")).await);
    post(&t, &company, &one("ig_cover")).await.ok();
    refused(post(&t, &lead, &one("ig_icon")).await);
    post(&t, &lead, &with_target("ig_icon", &ig)).await.ok();
    refused(post(&t, &lead, &with_target("ig_icon", &other_ig)).await);
    refused(post(&t, &company, &with_target("ig_cover", "no-such-group")).await);
    post(&t, &plain, &one("user_cover")).await.ok();
    post(&t, &plain, &with_target("user_cover", &plain.id)).await.ok();
    refused(post(&t, &plain, &with_target("user_cover", &lead.id)).await);
    for user in [&plain, &lead, &company] {
        drop_with_media(&t.pool, user).await;
    }
}

#[tokio::test]
async fn the_quota_counts_open_pending_and_ready_uploads() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-quota").await;
    for _ in 0..10 {
        asset(&t.pool, &user, &USER_COVER, "PENDING", Some(600)).await;
    }
    let mut ready = Vec::new();
    for _ in 0..10 {
        ready.push(asset(&t.pool, &user, &IG_COVER, "READY", Some(3600)).await.0);
    }
    for (status, expires) in [("ATTACHED", None), ("PENDING", Some(-1)), ("READY", Some(-1)), ("FAILED", Some(600))] {
        asset(&t.pool, &user, &USER_COVER, status, expires).await;
    }
    post(&t, &user, &one("user_cover")).await.assert_bad(TOO_MANY);
    sqlx::query("UPDATE media_asset SET expires_at = UTC_TIMESTAMP(6) - INTERVAL 1 SECOND WHERE id = ?")
        .bind(&ready[0])
        .execute(&t.pool)
        .await
        .unwrap();
    post(&t, &user, &one("user_cover")).await.ok();
    post(&t, &user, &one("user_cover")).await.assert_bad(TOO_MANY);
    drop_with_media(&t.pool, &user).await;
}

#[tokio::test]
async fn uploads_wait_for_the_users_row_and_refuse_a_suspended_one() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-lock").await;
    let req = || json_request("POST", PATH, Some(&token(&user)), &one("user_cover"));
    t.behind_user_lock(&user.id, false, req()).await.ok();
    t.behind_user_lock(&user.id, true, req()).await.assert_bad("User not found");
    drop_with_media(&t.pool, &user).await;
}
