//! The reader routes (#65-#74): likes, bookmarks, their status, reading
//! progress and the reader's own page (W4-MUC-12, W4-MUC-19).

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::Cast;
use super::comments::exec;

/// A comic's counter column, as text.
async fn counter(c: &Cast, comic: &str, column: &str) -> String {
    c.cell("comic", column, comic).await.unwrap()
}

/// Asserts a 400 "Validation failed." whose `response` is `errors`.
#[track_caller]
fn refused(res: &crate::common::Res, errors: &Value) {
    res.assert_bad("Validation failed.");
    assert_eq!(res.response(), errors, "{}", res.json);
}

#[tokio::test]
async fn likes_and_bookmarks_count_once_per_reader() {
    // 0 creator, 1 reader, 2 another reader.
    let Some(c) = Cast::start(&[], &[&[], &[], &[]]).await else { return };
    let comic = c.comic(0, "published").await;
    for (kind, column, added, duplicate, removed, missing) in [
        (
            "likes",
            "like_count",
            "Comic liked successfully",
            "Comic already liked.",
            "Comic unliked successfully",
            "Comic like not found.",
        ),
        (
            "bookmarks",
            "bookmark_count",
            "Comic bookmarked successfully",
            "Comic already bookmarked.",
            "Comic bookmark removed successfully",
            "Comic bookmark not found.",
        ),
    ] {
        let path = format!("reader/comics/{comic}/{kind}/");
        assert_eq!(c.bare("POST", &path, None).await.status, StatusCode::FORBIDDEN, "{kind}: login needed");
        assert_eq!(c.bare("DELETE", &path, None).await.status, StatusCode::FORBIDDEN);
        assert_eq!(c.bare("POST", &path, Some(1)).await.ok(), &json!({"message": added}), "{kind}");
        c.bare("POST", &path, Some(2)).await.ok();
        assert_eq!(counter(&c, &comic, column).await, "2", "{kind}");
        let res = c.bare("POST", &path, Some(1)).await;
        assert_eq!((res.status, res.general()), (StatusCode::CONFLICT, Some(duplicate)), "{}", res.json);
        assert_eq!(counter(&c, &comic, column).await, "2", "{kind}: a duplicate counts nothing");
        assert_eq!(c.bare("DELETE", &path, Some(1)).await.ok(), &json!({"message": removed}));
        assert_eq!(counter(&c, &comic, column).await, "1", "{kind}");
        let res = c.bare("DELETE", &path, Some(1)).await;
        assert_eq!((res.status, res.general()), (StatusCode::NOT_FOUND, Some(missing)), "{}", res.json);
        exec(&c, &format!("UPDATE comic SET {column} = 0 WHERE id = ?"), &[&comic]).await;
        c.bare("DELETE", &path, Some(2)).await.ok();
        assert_eq!(counter(&c, &comic, column).await, "0", "{kind}: never below 0");
    }
    c.finish().await;
}

#[tokio::test]
async fn only_published_live_comics_take_likes_and_bookmarks() {
    // 0 creator (who still cannot like a draft), 1 reader.
    let Some(c) = Cast::start(&[], &[&[], &[]]).await else { return };
    let draft = c.comic(0, "draft").await;
    let gone = c.comic(0, "published").await;
    exec(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&gone]).await;
    let unavailable = json!({"comic_id": ["Comic not found or not available."]});
    for comic in [&draft, &gone, &"no-such-comic".to_owned()] {
        for kind in ["likes", "bookmarks"] {
            for who in [0, 1] {
                refused(&c.bare("POST", &format!("reader/comics/{comic}/{kind}/"), Some(who)).await, &unavailable);
            }
        }
    }
    assert_eq!(counter(&c, &draft, "like_count").await, "0");
    c.finish().await;
}

#[tokio::test]
async fn interaction_status_is_the_callers_own() {
    let Some(c) = Cast::start(&[], &[&[], &[], &[]]).await else { return };
    let comic = c.comic(0, "published").await;
    let path = format!("reader/comics/{comic}/interaction-status/");
    assert_eq!(c.get(&path, None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(c.get(&path, Some(1)).await.ok(), &json!({"is_liked": false, "is_bookmarked": false}));
    c.bare("POST", &format!("reader/comics/{comic}/likes/"), Some(1)).await.ok();
    c.bare("POST", &format!("reader/comics/{comic}/bookmarks/"), Some(2)).await.ok();
    assert_eq!(c.get(&path, Some(1)).await.ok(), &json!({"is_liked": true, "is_bookmarked": false}));
    assert_eq!(c.get(&path, Some(2)).await.ok(), &json!({"is_liked": false, "is_bookmarked": true}));
    c.finish().await;
}

#[tokio::test]
async fn progress_is_saved_once_per_comic() {
    let Some(c) = Cast::start(&[], &[&[], &[], &[]]).await else { return };
    let comic = c.comic(0, "published").await;
    let chapter = c.chapter(&comic, 0, "1.00", "published").await;
    c.page(&chapter, 0, 1, "p/1.png").await;
    c.page(&chapter, 0, 2, "p/2.png").await;
    let path = format!("reader/comics/{comic}/progress/");
    assert_eq!(c.get(&path, None).await.status, StatusCode::FORBIDDEN);
    assert_eq!(c.json("PUT", &path, None, &json!({})).await.status, StatusCode::FORBIDDEN);
    assert_eq!(c.get(&path, Some(1)).await.ok(), &json!({}), "none yet");
    let res = c.json("PUT", &path, Some(1), &json!({})).await;
    assert_eq!(res.general(), Some("Reading progress saved successfully"));
    let first = res.ok().clone();
    assert_eq!((first["comic_id"].as_str(), first["last_chapter_id"].clone()), (Some(comic.as_str()), Value::Null));
    let body = json!({"last_chapter_id": chapter, "last_page_number": 2});
    let saved = c.json("PUT", &path, Some(1), &body).await.ok().clone();
    assert_eq!(saved["id"], first["id"], "one row per reader and comic");
    assert_eq!(
        (saved["last_chapter_id"].as_str(), saved["last_page_number"].as_i64()),
        (Some(chapter.as_str()), Some(2))
    );
    let read = c.get(&path, Some(1)).await.ok().clone();
    assert_eq!((read["id"].clone(), read["last_page_number"].clone()), (first["id"].clone(), json!(2)));
    assert!(read["updated_at"].is_string());
    assert_eq!(c.get(&path, Some(2)).await.ok(), &json!({}), "the caller's own");
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM comic_reading_progress WHERE comic_id = ?")
        .bind(&comic)
        .fetch_one(c.pool())
        .await
        .unwrap();
    assert_eq!(rows, 1);
    c.finish().await;
}

#[tokio::test]
async fn progress_names_a_real_place() {
    let Some(c) = Cast::start(&[], &[&[], &[]]).await else { return };
    let comic = c.comic(0, "published").await;
    let other = c.comic(0, "published").await;
    let draft_comic = c.comic(0, "draft").await;
    let chapter = c.chapter(&comic, 0, "1.00", "published").await;
    let draft = c.chapter(&comic, 0, "2.00", "draft").await;
    let elsewhere = c.chapter(&other, 0, "1.00", "published").await;
    c.page(&chapter, 0, 1, "p/1.png").await;
    let path = format!("reader/comics/{comic}/progress/");
    let not_here = json!({"last_chapter_id": ["Chapter not found, not published, or does not belong to this comic."]});
    for bad in [&draft, &elsewhere] {
        refused(&c.json("PUT", &path, Some(1), &json!({"last_chapter_id": bad})).await, &not_here);
    }
    let body = json!({"last_chapter_id": chapter, "last_page_number": 9});
    refused(
        &c.json("PUT", &path, Some(1), &body).await,
        &json!({"last_page_number": ["Page not found in this chapter."]}),
    );
    let body = json!({"last_page_number": 1});
    let no_chapter = json!({"last_page_number": ["Cannot provide page number without chapter."]});
    refused(&c.json("PUT", &path, Some(1), &body).await, &no_chapter);
    let body = json!({"page": 1, "last_page_number": "x"});
    refused(&c.json("PUT", &path, Some(1), &body).await, &json!({"page": ["Unknown field."]}));
    let body = json!({"last_page_number": "x"});
    refused(
        &c.json("PUT", &path, Some(1), &body).await,
        &json!({"last_page_number": ["A valid integer is required."]}),
    );
    let unavailable = json!({"comic_id": ["Comic not found or not available."]});
    refused(&c.json("PUT", &format!("reader/comics/{draft_comic}/progress/"), Some(1), &json!({})).await, &unavailable);
    let res = c.json("PUT", &path, Some(1), &json!([1, 2])).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "W4-MUC-19: {}", res.json);
    assert_eq!(c.get(&path, Some(1)).await.ok(), &json!({}), "nothing was saved");
    c.finish().await;
}

#[tokio::test]
async fn the_readers_page_counts_and_lists_their_own() {
    // 0 creator, 1 reader, 2 another reader.
    let Some(c) = Cast::start(&[], &[&[], &[], &[]]).await else { return };
    let tag = super::mark();
    let first = c.comic_with(0, "published", &format!("{tag} Alpha"), None).await;
    let second = c.comic_with(0, "published", &format!("{tag} Beta"), None).await;
    let gone = c.comic_with(0, "published", &format!("{tag} Gamma"), None).await;
    for comic in [&first, &second, &gone] {
        c.bare("POST", &format!("reader/comics/{comic}/bookmarks/"), Some(1)).await.ok();
        c.json("PUT", &format!("reader/comics/{comic}/progress/"), Some(1), &json!({})).await.ok();
    }
    c.bare("POST", &format!("reader/comics/{first}/likes/"), Some(1)).await.ok();
    c.bare("POST", &format!("reader/comics/{second}/bookmarks/"), Some(2)).await.ok();
    exec(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&gone]).await;
    for path in ["reader/me/", "reader/me/bookmarks/", "reader/me/progress/"] {
        assert_eq!(c.get(path, None).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    let me = c.get("reader/me/", Some(1)).await.ok().clone();
    assert_eq!(me["stats"], json!({"total_likes": 1, "total_bookmarks": 3, "in_progress": 3}));
    assert_eq!((me["user"]["id"].as_str(), me["user"]["muid"].as_str()), (Some(c.id(1)), Some(c.muid(1))));
    let res = c.get("reader/me/bookmarks/", Some(1)).await;
    let rows = res.ok()["data"].as_array().unwrap().clone();
    let comics: Vec<&str> = rows.iter().map(|r| r["comic_id"].as_str().unwrap()).collect();
    assert_eq!(comics.len(), 2, "not a deleted comic's: {rows:?}");
    assert!(comics.contains(&first.as_str()) && comics.contains(&second.as_str()));
    let row = rows.iter().find(|r| r["comic_id"] == first.as_str()).unwrap();
    assert_eq!(row["title"], format!("{tag} Alpha"));
    assert!(row["bookmarked_at"].is_string() && row["slug"].is_string(), "{row}");
    assert_eq!(res.ok()["pagination"]["count"], 2);
    let res = c.get(&format!("reader/me/bookmarks/?search={tag}%20beta"), Some(1)).await;
    let found: Vec<&Value> = res.ok()["data"].as_array().unwrap().iter().map(|r| &r["comic_id"]).collect();
    assert_eq!(found, [&json!(second)]);
    let res = c.get("reader/me/progress/?perPage=1", Some(1)).await;
    assert_eq!(res.ok()["data"].as_array().unwrap().len(), 1);
    assert_eq!(res.ok()["pagination"]["count"], 2);
    let row = &res.ok()["data"][0];
    assert!(row["last_read_at"].is_string() && row.get("last_page_number").is_some(), "{row}");
    let other = c.get("reader/me/bookmarks/", Some(2)).await;
    assert_eq!(other.ok()["data"].as_array().unwrap().len(), 1, "the caller's own");
    c.finish().await;
}
