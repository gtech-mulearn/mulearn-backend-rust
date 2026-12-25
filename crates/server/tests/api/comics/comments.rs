//! Comments: lists, creates, edits and deletes (#57-#60, #63, #64), with
//! visibility (H-Q8, W4-MUC-2, W4-MUC-9, W4-MUC-18), counters (W4-MUC-12)
//! and the create limit (W4-MUC-4).

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::Cast;
use crate::common::put_picture;

/// Runs `sql` with `args` bound in order.
pub async fn exec(c: &Cast, sql: &str, args: &[&str]) {
    args.iter()
        .fold(sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())), |q, a| q.bind(a.to_string()))
        .execute(c.pool())
        .await
        .unwrap();
}

/// Soft-deletes comment `id` as `by`.
pub async fn delete_comment(c: &Cast, id: &str, by: &str) {
    exec(c, "UPDATE comic_comment SET deleted_at = UTC_TIMESTAMP(), deleted_by = ? WHERE id = ?", &[by, id]).await;
}

/// The ids of a list's `data`, in order.
fn ids(res: &crate::common::Res) -> Vec<String> {
    res.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect()
}

/// The comic's `comment_count`.
async fn count(c: &Cast, comic: &str) -> String {
    c.cell("comic", "comment_count", comic).await.unwrap()
}

#[tokio::test]
async fn comic_comments_are_seen_as_their_comic_is() {
    // 0 creator, 1 editor, 2 writer, 3 stranger, 4 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[], &[], &[], &["Admins"]]).await else { return };
    let draft = c.comic(0, "draft").await;
    c.contributor(&draft, 1, "editor").await;
    c.contributor(&draft, 2, "writer").await;
    let note = c.comment(&draft, None, None, 0, "first").await;
    let path = format!("comments/comic/{draft}/list/");
    for who in [None, Some(2), Some(3)] {
        let res = c.get(&path, who).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{who:?}: {}", res.json);
        assert_eq!(res.general(), Some("Comic not found"));
        assert_eq!(res.json["statusCode"], 404);
    }
    assert_eq!(c.bad_token("GET", &path).await.status, StatusCode::NOT_FOUND, "a refused token is anonymous");
    for who in [0, 1, 4] {
        assert_eq!(ids(&c.get(&path, Some(who)).await), [note.as_str()], "{who}");
    }
    let open = c.comic(0, "published").await;
    let note = c.comment(&open, None, None, 3, "hello").await;
    let path = format!("comments/comic/{open}/list/");
    assert_eq!(ids(&c.get(&path, None).await), [note.as_str()]);
    let res = c.bad_token("GET", &path).await;
    assert_eq!(ids(&res), [note]);
    assert_eq!(res.response()["data"][0]["is_owner"], false);
    exec(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&open]).await;
    assert_eq!(c.get(&path, Some(4)).await.status, StatusCode::NOT_FOUND, "a deleted comic hides its comments");
    c.finish().await;
}

#[tokio::test]
async fn a_deleted_parent_with_live_replies_shows_no_author() {
    let Some(c) = Cast::start(&[], &[&[], &[], &[]]).await else { return };
    put_picture(&c.t.media, "profile", c.id(2));
    let comic = c.comic(0, "published").await;
    let top = c.comment(&comic, None, None, 1, "secret").await;
    let reply = c.comment(&comic, None, Some(&top), 2, "an answer").await;
    let gone_reply = c.comment(&comic, None, Some(&top), 2, "gone").await;
    let lonely = c.comment(&comic, None, None, 1, "nobody answered").await;
    for id in [&top, &gone_reply, &lonely] {
        delete_comment(&c, id, c.id(1)).await;
    }
    let res = c.get(&format!("comments/comic/{comic}/list/?search=sec"), Some(1)).await;
    assert_eq!(ids(&res), [top.as_str()]);
    let none = c.get(&format!("comments/comic/{comic}/list/?search=zzz"), Some(1)).await;
    assert_eq!(none.ok()["pagination"]["count"], 0);
    let res = c.get(&format!("comments/comic/{comic}/list/"), Some(1)).await;
    assert_eq!(ids(&res), [top.as_str()], "a deleted comment without live replies is gone");
    assert_eq!(res.response()["pagination"]["count"], 1);
    let row = &res.response()["data"][0];
    assert_eq!(row["message"], "[deleted]");
    assert_eq!(row["user"], Value::Null, "{row}");
    assert_eq!((row["is_deleted"].clone(), row["is_owner"].clone()), (json!(true), json!(true)));
    assert_eq!((row["comic_id"].as_str(), row["chapter_id"].clone()), (Some(comic.as_str()), Value::Null));
    assert_eq!(row["reply_count"], 1);
    let shown = &row["replies"][0];
    assert_eq!(shown["id"], reply.as_str());
    assert_eq!(shown["parent_id"], top.as_str());
    assert_eq!(shown["message"], "an answer");
    assert_eq!(shown["is_owner"], false);
    assert_eq!(shown["is_edited"], false);
    assert_eq!(shown["user"]["id"], c.id(2));
    assert_eq!(shown["user"]["muid"], c.muid(2));
    let pic = format!("http://media.test/muback-media/user/profile/{}.png", c.id(2));
    assert_eq!(shown["user"]["profile_pic"], pic.as_str());
    c.finish().await;
}

#[tokio::test]
async fn chapter_comments_follow_their_chapter() {
    let Some(c) = Cast::start(&[], &[&[], &[]]).await else { return };
    let comic = c.comic(0, "published").await;
    let open = c.chapter(&comic, 0, "1.00", "published").await;
    let draft = c.chapter(&comic, 0, "2.00", "draft").await;
    let gone = c.chapter(&comic, 0, "3.00", "published").await;
    let on_comic = c.comment(&comic, None, None, 1, "comic").await;
    let on_open = c.comment(&comic, Some(&open), None, 1, "open").await;
    let on_draft = c.comment(&comic, Some(&draft), None, 0, "draft").await;
    let on_gone = c.comment(&comic, Some(&gone), None, 0, "gone").await;
    exec(&c, "UPDATE chapter SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&gone]).await;
    assert_eq!(ids(&c.get(&format!("comments/chapter/{open}/list/"), None).await), [on_open.as_str()]);
    let hidden = c.get(&format!("comments/chapter/{draft}/list/"), Some(1)).await;
    assert_eq!(hidden.status, StatusCode::NOT_FOUND);
    assert_eq!(hidden.general(), Some("Chapter not found"));
    assert_eq!(ids(&c.get(&format!("comments/chapter/{draft}/list/"), Some(0)).await), [on_draft.as_str()]);
    let deleted = c.get(&format!("comments/chapter/{gone}/list/"), Some(0)).await;
    assert_eq!(deleted.status, StatusCode::NOT_FOUND);
    let mut seen = ids(&c.get(&format!("comments/comic/{comic}/list/"), None).await);
    seen.sort();
    let mut want = vec![on_comic.clone(), on_open.clone()];
    want.sort();
    assert_eq!(seen, want, "no comments of hidden or deleted chapters");
    let mut seen = ids(&c.get(&format!("comments/comic/{comic}/list/"), Some(0)).await);
    seen.sort();
    let mut want = vec![on_comic, on_open, on_draft];
    want.sort();
    assert_eq!(seen, want, "the creator sees the draft chapter's comments, never a deleted chapter's");
    assert!(!seen.contains(&on_gone));
    exec(&c, "UPDATE comic SET status = 'draft' WHERE id = ?", &[&comic]).await;
    let res = c.get(&format!("comments/chapter/{open}/list/"), None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "a published chapter of a draft comic is hidden");
    c.finish().await;
}

#[tokio::test]
async fn creates_count_and_check_their_parent() {
    let Some(c) = Cast::start(&[("MULEARN_RS_THROTTLE_FACTOR", "100")], &[&[], &[]]).await else { return };
    let comic = c.comic(0, "published").await;
    let path = format!("comments/comic/{comic}/create/");
    assert_eq!(c.json("POST", &path, None, &json!({"message": "x"})).await.status, StatusCode::FORBIDDEN);
    let res = c.json("POST", &path, Some(1), &json!({"message": "  Nice work  "})).await;
    assert_eq!(res.general(), Some("Comment created successfully"));
    let made = res.ok().clone();
    let top = made["id"].as_str().unwrap().to_owned();
    assert_eq!(made["message"], "Nice work");
    assert_eq!((made["comic_id"].as_str(), made["chapter_id"].clone()), (Some(comic.as_str()), Value::Null));
    assert_eq!((made["parent_id"].clone(), made["is_edited"].clone()), (Value::Null, json!(false)));
    assert_eq!(made["user"]["id"], c.id(1));
    assert_eq!(made["user"]["profile_pic"], Value::Null);
    assert_eq!(count(&c, &comic).await, "1");
    let reply = c.json("POST", &path, Some(0), &json!({"message": "thanks", "parent_id": top})).await;
    let reply_id = reply.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(reply.response()["parent_id"], top.as_str());
    assert_eq!(count(&c, &comic).await, "2");
    let other = c.comic(0, "published").await;
    let foreign = c.comment(&other, None, None, 0, "elsewhere").await;
    let chapter = c.chapter(&comic, 0, "1.00", "published").await;
    let on_chapter = c.comment(&comic, Some(&chapter), None, 0, "chapter").await;
    let dead = c.comment(&comic, None, None, 0, "dead").await;
    delete_comment(&c, &dead, c.id(0)).await;
    for (parent, text) in [
        ("missing-id", "Parent comment not found"),
        (reply_id.as_str(), "Replies can only be made to top-level comments"),
        (foreign.as_str(), "Parent comment does not belong to this comic"),
        (dead.as_str(), "Cannot reply to a deleted comment"),
        (on_chapter.as_str(), "Replies to chapter comments must use the chapter endpoint"),
    ] {
        let res = c.json("POST", &path, Some(1), &json!({"message": "x", "parent_id": parent})).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{parent}: {}", res.json);
        assert_eq!(res.json["message"]["parent_id"], json!([text]), "{}", res.json);
    }
    let chapter_path = format!("comments/chapter/{chapter}/create/");
    let res = c.json("POST", &chapter_path, Some(1), &json!({"message": "x", "parent_id": top})).await;
    assert_eq!(res.json["message"]["parent_id"], json!(["Parent comment does not belong to this chapter"]));
    let res = c.json("POST", &chapter_path, Some(1), &json!({"message": "y", "parent_id": on_chapter})).await;
    assert_eq!(res.ok()["chapter_id"], chapter.as_str());
    assert_eq!(count(&c, &comic).await, "3", "a chapter comment counts on its comic");
    let res = c.json("POST", &path, Some(1), &json!({"message": "   ", "user_id": "x"})).await;
    assert_eq!(res.json["message"], json!({"general": [], "user_id": ["Unknown field."]}));
    let res = c.json("POST", &path, Some(1), &json!({"message": "   "})).await;
    assert_eq!(res.json["message"]["message"], json!(["This field may not be blank."]));
    assert_eq!(count(&c, &comic).await, "3");
    c.finish().await;
}

#[tokio::test]
async fn creates_need_a_seen_live_place() {
    // 0 creator, 1 stranger, 2 editor.
    let Some(c) = Cast::start(&[], &[&[], &[], &[]]).await else { return };
    let draft = c.comic(0, "draft").await;
    c.contributor(&draft, 2, "editor").await;
    let body = json!({"message": "hi"});
    let res = c.json("POST", &format!("comments/comic/{draft}/create/"), Some(1), &body).await;
    assert_eq!((res.status, res.general()), (StatusCode::NOT_FOUND, Some("Comic not found")));
    for who in [0, 2] {
        c.json("POST", &format!("comments/comic/{draft}/create/"), Some(who), &body).await.ok();
    }
    let open = c.comic(0, "published").await;
    let hidden = c.chapter(&open, 0, "1.00", "draft").await;
    let res = c.json("POST", &format!("comments/chapter/{hidden}/create/"), Some(1), &body).await;
    assert_eq!((res.status, res.general()), (StatusCode::NOT_FOUND, Some("Chapter not found")));
    c.json("POST", &format!("comments/chapter/{hidden}/create/"), Some(0), &body).await.ok();
    exec(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&open]).await;
    let res = c.json("POST", &format!("comments/chapter/{hidden}/create/"), Some(0), &body).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "a chapter of a deleted comic");
    let res = c.json("POST", &format!("comments/comic/{open}/create/"), Some(0), &body).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "a deleted comic");
    c.finish().await;
}

#[tokio::test]
async fn only_the_author_edits_or_deletes() {
    let Some(c) = Cast::start(&[], &[&[], &[], &["Admins"]]).await else { return };
    let comic = c.comic(0, "published").await;
    let mine = c.comment(&comic, None, None, 1, "before").await;
    exec(&c, "UPDATE comic SET comment_count = 1 WHERE id = ?", &[&comic]).await;
    let path = format!("comments/{mine}/");
    for who in [0, 2] {
        let res = c.json("PATCH", &path, Some(who), &json!({"message": "x"})).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
        assert_eq!(
            (res.general(), res.json["statusCode"].clone()),
            (Some("You can only edit your own comments"), json!(403))
        );
        let res = c.bare("DELETE", &path, Some(who)).await;
        assert_eq!(res.general(), Some("You can only delete your own comments"));
    }
    let res = c.json("PATCH", &path, Some(1), &json!({"message": "after", "x": 1})).await;
    assert_eq!(res.json["message"]["x"], json!(["Unknown field."]));
    let res = c.json("PATCH", &path, Some(1), &json!({"message": " after "})).await;
    assert_eq!(res.general(), Some("Comment updated successfully"));
    let shown = res.ok();
    assert_eq!((shown["id"].as_str(), shown["message"].as_str()), (Some(mine.as_str()), Some("after")));
    assert_eq!(shown["is_edited"], true);
    assert_eq!(c.cell("comic_comment", "message", &mine).await.as_deref(), Some("after"));
    let missing = c.json("PATCH", "comments/no-such-comment/", Some(1), &json!({"message": "x"})).await;
    assert_eq!((missing.status, missing.general()), (StatusCode::NOT_FOUND, Some("Comment not found")));
    let res = c.bare("DELETE", &path, Some(1)).await;
    assert_eq!(res.general(), Some("Comment deleted successfully"));
    res.ok();
    assert_eq!(count(&c, &comic).await, "0");
    assert_eq!(c.cell("comic_comment", "deleted_by", &mine).await.as_deref(), Some(c.id(1)));
    c.json("PATCH", &path, Some(1), &json!({"message": "x"})).await.assert_bad("Cannot edit a deleted comment");
    c.bare("DELETE", &path, Some(1)).await.assert_bad("Comment has already been deleted");
    let other = c.comment(&comic, None, None, 1, "again").await;
    c.bare("DELETE", &format!("comments/{other}/"), Some(1)).await.ok();
    assert_eq!(count(&c, &comic).await, "0", "never below 0");
    let late = c.comment(&comic, None, None, 1, "late").await;
    exec(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&comic]).await;
    let res = c.json("PATCH", &format!("comments/{late}/"), Some(1), &json!({"message": "x"})).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "a comment of a deleted comic");
    assert_eq!(c.bare("DELETE", &format!("comments/{late}/"), Some(1)).await.status, StatusCode::NOT_FOUND);
    c.finish().await;
}

#[tokio::test]
async fn comment_creates_are_limited_per_account() {
    let Some(c) = Cast::start(&[("MULEARN_RS_THROTTLE_FACTOR", "1")], &[&[], &[]]).await else { return };
    let comic = c.comic(0, "published").await;
    let path = format!("comments/comic/{comic}/create/");
    for n in 0..comics::COMMENTS_PER_MINUTE {
        c.json("POST", &path, Some(1), &json!({"message": format!("note {n}")})).await.ok();
    }
    let res = c.json("POST", &path, Some(1), &json!({"message": "one more"})).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS, "{}", res.json);
    let chapter = c.chapter(&comic, 0, "1.00", "published").await;
    let res = c.json("POST", &format!("comments/chapter/{chapter}/create/"), Some(1), &json!({"message": "x"})).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS, "one limit for both creates");
    c.json("POST", &path, Some(0), &json!({"message": "another account"})).await.ok();
    assert_eq!(count(&c, &comic).await, (comics::COMMENTS_PER_MINUTE + 1).to_string());
    c.finish().await;
}
