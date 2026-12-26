//! The worker's calls: `complete/` (PENDING to READY, repeats, refusals,
//! W5-MDA-2, -3, -4) and `resolve/`, both behind the service key.

use axum::body::Body;
use axum::http::StatusCode;
use platform::media_attach::{IG_COVER, USER_COVER};
use serde_json::{Value, json};

use super::harness::{SERVICE_KEY, asset, drop_with_media, status};
use crate::common::{Res, TestApp, adding_accounts, request, throwaway};

fn complete_path(upload: &str) -> String {
    format!("media/internal/uploads/{upload}/complete/")
}

async fn complete(t: &TestApp, upload: &str, key: Option<&str>, body: &Value) -> Res {
    let mut req = request("POST", &complete_path(upload), None).header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("x-media-service-key", k);
    }
    t.call(req.body(Body::from(body.to_string())).unwrap()).await
}

async fn resolve(t: &TestApp, media: &str, key: Option<&str>) -> Res {
    let mut req = request("GET", &format!("media/internal/{media}/resolve/"), None);
    if let Some(k) = key {
        req = req.header("x-media-service-key", k);
    }
    t.call(req.body(Body::empty()).unwrap()).await
}

fn report(media: &str, key: &str) -> Value {
    json!({"media_id": media, "storage_key": key, "mime_type": "image/webp", "size_bytes": 4321,
           "width": 1200, "height": 70_000, "etag": "etag-9"})
}

fn assert_failed(res: &Res, code: u16, text: &str) {
    assert_eq!((res.status.as_u16(), &res.json["statusCode"]), (code, &json!(code)), "{}", res.json);
    assert_eq!((res.general(), &res.json["hasError"]), (Some(text), &json!(true)), "{}", res.json);
}

#[tokio::test]
async fn completion_moves_pending_to_ready_once() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-done").await;
    let (media, upload, key) = asset(&t.pool, &user, &IG_COVER, "PENDING", Some(600)).await;
    let done = complete(&t, &upload, Some(SERVICE_KEY), &report(&media, &key)).await;
    assert_eq!(done.ok(), &json!({"media_id": media, "status": "READY"}));
    let row: (String, Option<String>, u32, u16, u16, Option<String>, i64) = sqlx::query_as(
        "SELECT CAST(status AS CHAR), mime_type, size_bytes, width, height, etag,
                TIMESTAMPDIFF(MINUTE, UTC_TIMESTAMP(6), expires_at)
         FROM media_asset WHERE id = ?",
    )
    .bind(&media)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(row, ("READY".into(), Some("image/webp".into()), 4321, 1200, 65_535, Some("etag-9".into()), 1439));
    let changed = json!({"media_id": media, "storage_key": key, "size_bytes": 1});
    let again = complete(&t, &upload, Some(SERVICE_KEY), &changed).await;
    assert_eq!(again.ok(), &json!({"media_id": media, "status": "READY"}), "a repeat changes nothing");
    let size: u32 = sqlx::query_scalar("SELECT size_bytes FROM media_asset WHERE id = ?")
        .bind(&media)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(size, 4321);
    drop_with_media(&t.pool, &user).await;
}

#[tokio::test]
async fn completion_refusals_are_4xx_with_djangos_texts() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-refuse").await;
    let (media, upload, key) = asset(&t.pool, &user, &USER_COVER, "PENDING", Some(600)).await;
    let ok_body = report(&media, &key);
    for sent in [None, Some("wrong"), Some("")] {
        let res = complete(&t, &upload, sent, &ok_body).await;
        assert_failed(&res, 403, "You do not have permission to perform this action.");
    }
    let res = complete(&t, "upl_NoSuchUpload00000000000", Some(SERVICE_KEY), &ok_body).await;
    assert_failed(&res, 404, "Unknown upload");
    let res = complete(&t, &upload.to_uppercase(), Some(SERVICE_KEY), &ok_body).await;
    assert_failed(&res, 404, "Unknown upload");
    let res = complete(&t, &upload, Some(SERVICE_KEY), &json!([1])).await;
    assert_failed(&res, 409, "Upload details do not match");
    let mut other = ok_body.clone();
    other["storage_key"] = json!("user/cover/other.webp");
    assert_failed(&complete(&t, &upload, Some(SERVICE_KEY), &other).await, 409, "Upload details do not match");
    let mut huge = ok_body.clone();
    huge["size_bytes"] = json!(4_294_967_296_u64);
    let res = complete(&t, &upload, Some(SERVICE_KEY), &huge).await;
    assert_failed(&res, 409, "'size_bytes' must be a positive whole number");
    let mut png = ok_body.clone();
    png["mime_type"] = json!("image/png");
    assert_failed(&complete(&t, &upload, Some(SERVICE_KEY), &png).await, 409, "'mime_type' must be image/webp");
    assert_eq!(status(&t.pool, &media).await, "PENDING", "no refusal changes the row");

    let (late, late_upload, late_key) = asset(&t.pool, &user, &USER_COVER, "PENDING", Some(-1)).await;
    let res = complete(&t, &late_upload, Some(SERVICE_KEY), &report(&late, &late_key)).await;
    assert_failed(&res, 409, "Upload can no longer be completed (PENDING)");
    let (gone, gone_upload, gone_key) = asset(&t.pool, &user, &USER_COVER, "DELETING", None).await;
    let res = complete(&t, &gone_upload, Some(SERVICE_KEY), &report(&gone, &gone_key)).await;
    assert_failed(&res, 409, "Upload can no longer be completed (DELETING)");
    assert_eq!(status(&t.pool, &late).await, "PENDING");
    drop_with_media(&t.pool, &user).await;
}

#[tokio::test]
async fn resolve_names_only_attached_public_images() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-resolve").await;
    let (shown, _, key) = asset(&t.pool, &user, &IG_COVER, "ATTACHED", None).await;
    let (pending, _, _) = asset(&t.pool, &user, &IG_COVER, "PENDING", Some(600)).await;
    let (hidden, _, _) = asset(&t.pool, &user, &IG_COVER, "ATTACHED", None).await;
    sqlx::query("UPDATE media_asset SET visibility = 'PRIVATE' WHERE id = ?")
        .bind(&hidden)
        .execute(&t.pool)
        .await
        .unwrap();
    let got = resolve(&t, &shown, Some(SERVICE_KEY)).await;
    let want = json!({"media_id": shown, "storage_key": key, "status": "ATTACHED", "visibility": "PUBLIC",
                      "mime_type": "image/webp"});
    assert_eq!(got.ok(), &want);
    let keys: Vec<&str> = got.ok().as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["media_id", "storage_key", "status", "visibility", "mime_type"]);
    let swapped: String = shown[4..]
        .chars()
        .map(|c| if c.is_ascii_uppercase() { c.to_ascii_lowercase() } else { c.to_ascii_uppercase() })
        .collect();
    for id in [pending.as_str(), hidden.as_str(), &format!("med_{swapped}"), "med_short", "not-an-id"] {
        assert_failed(&resolve(&t, id, Some(SERVICE_KEY)).await, 404, "Not found");
    }
    let res = resolve(&t, &shown, Some("nope")).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_failed(&res, 403, "You do not have permission to perform this action.");
    drop_with_media(&t.pool, &user).await;
}

/// `user`'s cover slot holds `media` (a row `asset` made).
async fn attach_cover(t: &TestApp, user: &crate::common::Fixture, media: &str) {
    sqlx::query(
        "INSERT INTO media_attachment (media_id, target_type, target_id, role, sort_order, created_at)
         VALUES (?, ?, ?, ?, 0, UTC_TIMESTAMP(6))",
    )
    .bind(media)
    .bind(USER_COVER.target_type)
    .bind(&user.id)
    .bind(USER_COVER.role)
    .execute(&t.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn an_erased_accounts_r2_cover_is_no_longer_resolved() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let (gone, kept) = (throwaway(&t.pool, "mda-erase").await, throwaway(&t.pool, "mda-erase-other").await);
    let (cover, _, _) = asset(&t.pool, &gone, &USER_COVER, "ATTACHED", None).await;
    let (other, _, _) = asset(&t.pool, &kept, &USER_COVER, "ATTACHED", None).await;
    attach_cover(&t, &gone, &cover).await;
    attach_cover(&t, &kept, &other).await;
    resolve(&t, &cover, Some(SERVICE_KEY)).await.ok();

    let mut tx = t.pool.begin().await.unwrap();
    assert!(users::erase::erase(&mut tx, &gone.id, platform::time::now_micros()).await.unwrap());
    tx.commit().await.unwrap();
    assert_failed(&resolve(&t, &cover, Some(SERVICE_KEY)).await, 404, "Not found");
    assert_eq!(status(&t.pool, &cover).await, "ATTACHED", "kept for support to bring back");
    resolve(&t, &other, Some(SERVICE_KEY)).await.ok();

    let mut conn = t.pool.acquire().await.unwrap();
    let again = platform::media_attach::hide_slot(&mut conn, &USER_COVER, &gone.id, &gone.id).await.unwrap();
    assert_eq!(again, 0, "an image already private is not counted");
    let hidden = platform::media_attach::hide_slot(&mut conn, &USER_COVER, &kept.id, &kept.id).await.unwrap();
    assert_eq!(hidden, 1);
    drop(conn);
    drop_with_media(&t.pool, &gone).await;
    drop_with_media(&t.pool, &kept).await;
}
