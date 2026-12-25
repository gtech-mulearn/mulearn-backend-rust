//! Office Hours posters: uploads, this server's keys, and URLs for the
//! worker (W4-MED-1, W4-MED-5, W4-MED-6).

use serde_json::{Value, json};

use super::{Crew, POSTER_TASK, mark, send_parts};
use crate::common::{PNG, Res, wait_for_task};

/// This server's URL of a stored key.
fn url_of(key: &str) -> String {
    format!("http://media.test/muback-media/{key}")
}

/// The stored poster of record `id`.
async fn stored(c: &Crew, id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT poster_thumbnail FROM media_content WHERE id = ?")
        .bind(id)
        .fetch_one(c.pool())
        .await
        .unwrap()
}

/// Whether the file of `key` exists.
fn on_disk(c: &Crew, key: &str) -> bool {
    c.t.media.join(key).is_file()
}

/// An Office Hours create or edit with a poster upload of `bytes`.
async fn upload(c: &Crew, method: &str, path: &str, title: &str, bytes: &[u8]) -> Res {
    let parts = [
        ("title", None, title.as_bytes()),
        ("date", None, &b"27/06/2031"[..]),
        ("time", None, &b"10:00"[..]),
        ("poster_thumbnail", Some(("p.png", "image/png")), bytes),
    ];
    send_parts(&c.t, method, path, c.tok(0), &parts).await
}

/// The key a stored poster URL names.
fn key_of(res: &Value) -> String {
    let url = res["poster_thumbnail"].as_str().unwrap();
    let key = url.strip_prefix("http://media.test/muback-media/").unwrap().to_owned();
    let name = key.strip_prefix("media_content/posters/").unwrap();
    let (stem, ext) = name.rsplit_once('.').unwrap();
    assert!(ext == "png" && uuid::Uuid::parse_str(stem).is_ok(), "{key}");
    key
}

#[tokio::test]
async fn an_uploaded_poster_is_kept_replaced_and_cleared() {
    let Some(c) = Crew::start(&[], &[&["Associate"]]).await else { return };
    let m = mark();
    let res = upload(&c, "POST", "office-hours/", &m, PNG).await;
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    let first = key_of(res.ok());
    assert_eq!(stored(&c, &id).await.as_deref(), Some(first.as_str()), "the row keeps the key");
    assert!(on_disk(&c, &first));

    let path = format!("office-hours/{id}/");
    for same in [url_of(&first), first.clone(), format!("  {first} ")] {
        let res = c.json("PATCH", &path, Some(0), &json!({"poster_thumbnail": same})).await;
        assert_eq!(res.ok()["poster_thumbnail"], url_of(&first), "its own key or URL keeps it");
    }
    let res = upload(&c, "PATCH", &path, &m, PNG).await;
    let second = key_of(res.ok());
    assert_ne!(second, first);
    assert!(on_disk(&c, &second) && !on_disk(&c, &first), "a replaced poster's file goes");
    let res = c.json("PATCH", &path, Some(0), &json!({"poster_thumbnail": ""})).await;
    assert_eq!(res.ok()["poster_thumbnail"], Value::Null);
    assert_eq!(stored(&c, &id).await, None);
    assert!(!on_disk(&c, &second), "a cleared poster's file goes");

    let res = upload(&c, "POST", "office-hours/", &m, PNG).await;
    let (kept, other) = (key_of(res.ok()), res.ok()["id"].as_str().unwrap().to_owned());
    c.json("DELETE", &format!("office-hours/{other}/"), Some(0), &json!({})).await.ok();
    assert!(on_disk(&c, &kept), "a soft delete keeps the poster");

    let refused = upload(&c, "POST", "office-hours/", &format!("{m} bad"), b"not an image").await;
    refused.assert_bad("Invalid or corrupted image file");
    let made: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM media_content WHERE title = ?")
        .bind(format!("{m} bad"))
        .fetch_one(c.pool())
        .await
        .unwrap();
    assert_eq!(made, 0);
    let files = std::fs::read_dir(c.t.media.join("media_content/posters")).unwrap().count();
    assert_eq!(files, 1, "only the deleted record's poster is left");
    c.finish().await;
}

#[tokio::test]
async fn poster_text_is_a_url_for_the_worker_or_refused() {
    let Some(c) = Crew::start(&[], &[&["Admins"]]).await else { return };
    let m = mark();
    let body = |poster: &str| json!({"title": m, "date": "27/06/2031", "time": "10:00", "poster_thumbnail": poster});
    let foreign = format!("media_content/posters/{}.png", uuid::Uuid::new_v4());
    for (text, why) in [
        (foreign.as_str(), "File key must be an uploaded file."),
        ("../../etc/passwd", "File key must be an uploaded file."),
        ("http://media.test/muback-media/user/profile/x.png", "File key must be an uploaded file."),
        ("https://user@cdn.example/a.png", "File URL must be a valid http(s) URL."),
    ] {
        c.json("POST", "office-hours/", Some(0), &body(text)).await.assert_bad(why);
    }
    let made: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM media_content WHERE title = ?")
        .bind(&m)
        .fetch_one(c.pool())
        .await
        .unwrap();
    assert_eq!(made, 0, "a refused poster writes nothing (W4-MED-1)");

    let res = c.json("POST", "office-hours/", Some(0), &body("https://cdn.example/a.png")).await;
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(res.ok()["poster_thumbnail"], Value::Null, "the worker attaches it later");
    wait_for_task(POSTER_TASK, &json!([id, "https://cdn.example/a.png", "posters", "poster_thumbnail"])).await;

    // An edit hands over the URL and the key it replaces; the row keeps
    // its poster meanwhile (W4-MED-5).
    let res = upload(&c, "PATCH", &format!("office-hours/{id}/"), &m, PNG).await;
    let key = key_of(res.ok());
    let res = c
        .json(
            "PATCH",
            &format!("office-hours/{id}/"),
            Some(0),
            &json!({"poster_thumbnail": "https://cdn.example/b.png"}),
        )
        .await;
    assert_eq!(res.ok()["poster_thumbnail"], url_of(&key));
    assert_eq!(stored(&c, &id).await.as_deref(), Some(key.as_str()));
    wait_for_task(POSTER_TASK, &json!([id, "https://cdn.example/b.png", "posters", "poster_thumbnail", key])).await;
    sqlx::query("UPDATE media_content SET poster_thumbnail = 'https://old.example/x.png' WHERE id = ?")
        .bind(&id)
        .execute(c.pool())
        .await
        .unwrap();
    let res = c
        .json(
            "PATCH",
            &format!("office-hours/{id}/"),
            Some(0),
            &json!({"poster_thumbnail": "https://cdn.example/c.png"}),
        )
        .await;
    assert_eq!(res.ok()["poster_thumbnail"], "https://old.example/x.png");
    wait_for_task(POSTER_TASK, &json!([id, "https://cdn.example/c.png", "posters", "poster_thumbnail", null])).await;
    c.finish().await;
}
