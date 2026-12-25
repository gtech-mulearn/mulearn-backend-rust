//! Comment moderation (#61, #62): Comic Admin and Admins (H-Q4, W4-MUC-5),
//! the list's filters, and the removal's count and audit row.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::comments::{delete_comment, exec};
use super::{COMIC_ADMIN, Cast, audits};

/// The ids of a list's `data`, sorted.
fn ids(res: &crate::common::Res) -> Vec<String> {
    let mut ids: Vec<String> =
        res.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect();
    ids.sort();
    ids
}

fn sorted(mut v: Vec<&String>) -> Vec<String> {
    v.sort();
    v.into_iter().cloned().collect()
}

#[tokio::test]
async fn moderation_is_for_comic_admins_and_admins() {
    // 0 plain, 1 Comic Admin, 2 Admins, 3 IG Lead.
    let Some(c) = Cast::start(&[], &[&[], &[COMIC_ADMIN], &["Admins"], &["IG Lead"]]).await else { return };
    let comic = c.comic(0, "published").await;
    let note = c.comment(&comic, None, None, 0, "hello").await;
    let list = format!("comments/admin/?comic_id={comic}");
    assert_eq!(c.get(&list, None).await.status, StatusCode::FORBIDDEN);
    for who in [0, 3] {
        let res = c.get(&list, Some(who)).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{who}: {}", res.json);
        assert_eq!(res.json["statusCode"], 403);
        assert_eq!(c.bare("DELETE", &format!("comments/admin/{note}/"), Some(who)).await.status, StatusCode::FORBIDDEN);
    }
    for who in [1, 2] {
        assert_eq!(ids(&c.get(&list, Some(who)).await), [note.as_str()], "{who}");
    }
    assert_eq!(c.cell("comic_comment", "deleted_at", &note).await, None, "refused removals change nothing");
    c.finish().await;
}

#[tokio::test]
async fn the_moderation_list_filters_and_shows_everything() {
    // 0 author, 1 Comic Admin, 2 another author.
    let Some(c) = Cast::start(&[], &[&[], &[COMIC_ADMIN], &[]]).await else { return };
    let comic = c.comic(0, "draft").await;
    let chapter = c.chapter(&comic, 0, "1.00", "draft").await;
    let live = c.comment(&comic, None, None, 0, "a kind word").await;
    let reply = c.comment(&comic, None, Some(&live), 2, "a reply").await;
    let gone_reply = c.comment(&comic, None, Some(&live), 2, "gone").await;
    let removed = c.comment(&comic, None, None, 0, "a rude word").await;
    let on_chapter = c.comment(&comic, Some(&chapter), None, 2, "chapter talk").await;
    delete_comment(&c, &removed, c.id(1)).await;
    delete_comment(&c, &gone_reply, c.id(1)).await;
    let base = format!("comments/admin/?comic_id={comic}");
    let res = c.get(&base, Some(1)).await;
    assert_eq!(ids(&res), sorted(vec![&live, &reply, &on_chapter]), "live comments, replies included");
    let rows = res.response()["data"].as_array().unwrap().clone();
    let row = rows.iter().find(|r| r["id"] == live.as_str()).unwrap();
    assert_eq!(row["reply_count"], 1, "{row}");
    assert_eq!(row["comic_title"], c.cell("comic", "title", &comic).await.unwrap().as_str());
    assert_eq!((row["chapter_id"].clone(), row["chapter_title"].clone()), (Value::Null, Value::Null));
    assert_eq!((row["user"]["id"].as_str(), row["deleted_by_user"].clone()), (Some(c.id(0)), Value::Null));
    assert_eq!((row["is_deleted"].clone(), row["deleted_at"].clone()), (json!(false), Value::Null));
    let row = rows.iter().find(|r| r["id"] == on_chapter.as_str()).unwrap();
    assert_eq!(
        (row["chapter_id"].as_str(), row["chapter_title"].as_str()),
        (Some(chapter.as_str()), Some("Chapter 1.00"))
    );
    let res = c.get(&format!("{base}&include_deleted=True"), Some(1)).await;
    assert_eq!(ids(&res), sorted(vec![&live, &reply, &gone_reply, &removed, &on_chapter]));
    let res = c.get(&format!("{base}&deleted_only=true"), Some(1)).await;
    assert_eq!(ids(&res), sorted(vec![&gone_reply, &removed]));
    let row = res.response()["data"].as_array().unwrap().iter().find(|r| r["id"] == removed.as_str()).unwrap().clone();
    assert_eq!(row["message"], "a rude word", "moderators see the text");
    assert_eq!(row["user"]["id"], c.id(0), "and the author");
    assert_eq!(row["is_deleted"], true);
    assert!(row["deleted_at"].is_string());
    assert_eq!(row["deleted_by_user"], json!({"id": c.id(1), "full_name": "Throwaway", "muid": c.muid(1)}));
    assert_eq!(ids(&c.get(&format!("{base}&user_id={}", c.id(2)), Some(1)).await), sorted(vec![&reply, &on_chapter]));
    assert_eq!(ids(&c.get(&format!("{base}&chapter_id={chapter}"), Some(1)).await), [on_chapter.as_str()]);
    assert_eq!(ids(&c.get(&format!("{base}&search=KIND"), Some(1)).await), [live.as_str()]);
    exec(&c, "UPDATE chapter SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&chapter]).await;
    assert_eq!(ids(&c.get(&base, Some(1)).await), sorted(vec![&live, &reply]), "not a deleted chapter's");
    exec(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&comic]).await;
    assert_eq!(c.get(&base, Some(1)).await.ok()["pagination"]["count"], 0, "not a deleted comic's");
    c.finish().await;
}

#[tokio::test]
async fn a_removal_counts_down_and_is_audited() {
    // 0 author, 1 Comic Admin, 2 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[COMIC_ADMIN], &["Admins"]]).await else { return };
    let comic = c.comic(0, "published").await;
    let first = c.comment(&comic, None, None, 0, "one").await;
    let second = c.comment(&comic, None, None, 0, "two").await;
    exec(&c, "UPDATE comic SET comment_count = 1 WHERE id = ?", &[&comic]).await;
    let res = c.bare("DELETE", &format!("comments/admin/{first}/"), Some(1)).await;
    assert_eq!(res.general(), Some("Comment removed by moderator"));
    res.ok();
    assert_eq!(c.cell("comic_comment", "deleted_by", &first).await.as_deref(), Some(c.id(1)));
    assert_eq!(c.cell("comic", "comment_count", &comic).await.as_deref(), Some("0"));
    assert_eq!(audits(c.pool(), &first).await, [("COMIC_COMMENT_REMOVE".to_owned(), c.id(1).to_owned())]);
    let subject: Option<String> =
        sqlx::query_scalar("SELECT subject_user_id FROM system_action_log WHERE entity_id = ?")
            .bind(&first)
            .fetch_one(c.pool())
            .await
            .unwrap();
    assert_eq!(subject.as_deref(), Some(c.id(0)));
    c.bare("DELETE", &format!("comments/admin/{first}/"), Some(2)).await.assert_bad("Comment has already been deleted");
    c.bare("DELETE", &format!("comments/admin/{second}/"), Some(2)).await.ok();
    assert_eq!(c.cell("comic", "comment_count", &comic).await.as_deref(), Some("0"), "never below 0");
    let res = c.bare("DELETE", "comments/admin/no-such-comment/", Some(1)).await;
    assert_eq!((res.status, res.general()), (StatusCode::NOT_FOUND, Some("Comment not found")));
    let late = c.comment(&comic, None, None, 0, "late").await;
    exec(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&comic]).await;
    let res = c.bare("DELETE", &format!("comments/admin/{late}/"), Some(1)).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "a comment of a deleted comic");
    assert_eq!(audits(c.pool(), &late).await, Vec::<(String, String)>::new());
    c.finish().await;
}
