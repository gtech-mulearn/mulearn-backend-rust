//! Profile covers on R2 (ADR 0015): sent through a fake worker that checks
//! the grant and reports the upload, attached, read back R2 first, then the
//! disk file; worker refusals keep the route's texts; DELETE detaches; the
//! batched first-image read.

use axum::body::Body;
use axum::http::StatusCode;
use platform::media_attach::{USER_COVER, first_images};
use serde_json::Value;

use super::harness::{FakeWorker, asset, drop_with_media, status};
use crate::common::{
    Fixture, PNG, Pending, Res, TestApp, adding_accounts, multipart, put_picture, request, throwaway, token,
};

const PATH: &str = "dashboard/profile/cover-pic/";

/// An app whose worker is `fake`.
async fn app(fake: &FakeWorker) -> Option<TestApp> {
    let t = Pending::new(&[("MEDIA_WORKER_URL", &fake.url)]).await?.start().await;
    fake.attach(t.app.clone());
    Some(t)
}

async fn send(t: &TestApp, user: &Fixture, name: &str, bytes: &[u8]) -> Res {
    let (ct, body) = multipart("cover", Some(name), "image/png", bytes);
    t.call(request("POST", PATH, Some(&token(user))).header("content-type", ct).body(Body::from(body)).unwrap()).await
}

async fn delete(t: &TestApp, user: &Fixture) -> Res {
    t.call(request("DELETE", PATH, Some(&token(user))).body(Body::empty()).unwrap()).await
}

/// The media ids attached as `user`'s cover.
async fn attached(t: &TestApp, user: &Fixture) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT media_id FROM media_attachment WHERE target_type = 'user' AND target_id = ? AND role = 'cover'",
    )
    .bind(&user.id)
    .fetch_all(&t.pool)
    .await
    .unwrap()
}

fn media_id(url: &Value) -> String {
    url.as_str().unwrap().strip_prefix("http://img.test/v1/media/").expect("an R2 link").to_owned()
}

#[tokio::test]
async fn covers_go_to_r2_and_replace_the_disk_file() {
    let fake = FakeWorker::start().await;
    let Some(t) = app(&fake).await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-cover").await;
    put_picture(&t.media, "cover", &user.id);
    let disk = format!("http://media.test/muback-media/user/cover/{}.png", user.id);
    assert_eq!(
        t.get(PATH, Some(&token(&user))).await.ok()["cover_pic"],
        disk.as_str(),
        "the disk file until R2 has one"
    );

    let first = send(&t, &user, "a.png", PNG).await;
    let first_id = media_id(&first.ok()["cover_pic"]);
    let taken = fake.taken();
    assert_eq!(taken.len(), 1);
    let put = &taken[0];
    assert_eq!((put.grant.media_id.as_str(), put.grant.sub.as_str()), (first_id.as_str(), user.id.as_str()));
    assert_eq!(
        (put.grant.purpose.as_str(), put.content_type.as_str(), &put.bytes[..]),
        ("user_cover", "image/png", PNG)
    );
    assert!(put.grant.storage_key.starts_with("user/cover/"), "{}", put.grant.storage_key);
    assert_eq!(
        (attached(&t, &user).await, status(&t.pool, &first_id).await),
        (vec![first_id.clone()], "ATTACHED".into())
    );
    assert!(!t.media.join(format!("user/cover/{}.png", user.id)).exists(), "the disk file goes after the commit");

    let url = format!("http://img.test/v1/media/{first_id}");
    assert_eq!(t.get(PATH, Some(&token(&user))).await.ok()["cover_pic"], url.as_str());
    let own = t.get("dashboard/profile/user-profile/", Some(&token(&user))).await;
    assert_eq!(own.ok()["cover_pic"], url.as_str(), "profile responses read R2 first");

    let second = send(&t, &user, "b.png", PNG).await;
    let second_id = media_id(&second.ok()["cover_pic"]);
    assert_ne!(first_id, second_id);
    assert_eq!(attached(&t, &user).await, vec![second_id.clone()]);
    assert_eq!(status(&t.pool, &first_id).await, "DELETING", "the old cover is released");

    let removed = delete(&t, &user).await;
    assert_eq!(removed.general(), Some("Cover image removed successfully"));
    assert_eq!(attached(&t, &user).await, Vec::<String>::new());
    assert_eq!(status(&t.pool, &second_id).await, "DELETING");
    delete(&t, &user).await.assert_bad("No cover image found");
    assert_eq!(t.get(PATH, Some(&token(&user))).await.ok()["cover_pic"], Value::Null);
    drop_with_media(&t.pool, &user).await;
}

#[tokio::test]
async fn worker_refusals_keep_the_routes_texts() {
    let fake = FakeWorker::start().await;
    let Some(t) = app(&fake).await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-cover-bad").await;
    send(&t, &user, "a.gif", b"GIF89a....").await.assert_bad("Expected an image file");
    send(&t, &user, "a.png", b"not an image").await.assert_bad("Expected an image file");
    assert!(fake.taken().is_empty(), "nothing is sent for a file refused here");
    let pending = || async {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM media_asset WHERE created_by = ? AND status = 'PENDING'")
            .bind(&user.id)
            .fetch_one(&t.pool)
            .await
            .unwrap()
    };
    assert_eq!(pending().await, 0);
    for (status, text) in [
        (StatusCode::PAYLOAD_TOO_LARGE, Some("Cover image must be under 5 MB")),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("Expected an image file")),
        (StatusCode::BAD_GATEWAY, None),
    ] {
        *fake.refuse.lock().unwrap() = Some(status);
        let res = send(&t, &user, "a.png", PNG).await;
        match text {
            Some(text) => res.assert_bad(text),
            None => assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", res.json),
        }
    }
    assert_eq!(pending().await, 3, "a refused upload is left to expire");
    assert_eq!(attached(&t, &user).await, Vec::<String>::new());
    drop_with_media(&t.pool, &user).await;
}

#[tokio::test]
async fn an_unreachable_worker_is_a_server_error_and_disk_covers_still_delete() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let user = throwaway(&t.pool, "mda-cover-dead").await;
    let res = send(&t, &user, "a.png", PNG).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR, "{}", res.json);
    assert_eq!(attached(&t, &user).await, Vec::<String>::new());
    put_picture(&t.media, "cover", &user.id);
    assert_eq!(delete(&t, &user).await.general(), Some("Cover image removed successfully"));
    assert!(!t.media.join(format!("user/cover/{}.png", user.id)).exists());
    drop_with_media(&t.pool, &user).await;
}

#[tokio::test]
async fn the_first_image_of_each_target_is_read_in_one_query() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let (a, b) = (throwaway(&t.pool, "mda-first-a").await, throwaway(&t.pool, "mda-first-b").await);
    let mut ids = Vec::new();
    for (user, sort_order) in [(&a, 1), (&a, 0), (&a, 2), (&b, 0), (&b, 0)] {
        let (id, _, _) = asset(&t.pool, user, &USER_COVER, "ATTACHED", None).await;
        sqlx::query(
            "INSERT INTO media_attachment (media_id, target_type, target_id, role, sort_order)
             VALUES (?, 'user', ?, 'cover', ?)",
        )
        .bind(&id)
        .bind(&user.id)
        .bind(sort_order)
        .execute(&t.pool)
        .await
        .unwrap();
        ids.push(id);
    }
    let targets = [a.id.clone(), b.id.clone(), "no-such-user".to_owned()];
    let found = first_images(&t.pool, &USER_COVER, &targets).await.unwrap();
    assert_eq!(found.len(), 2, "a target without an image is left out");
    assert_eq!(found[&a.id], ids[1], "the lowest sort order");
    assert_eq!(found[&b.id], ids[3], "then the oldest attachment");
    drop_with_media(&t.pool, &a).await;
    drop_with_media(&t.pool, &b).await;
}
