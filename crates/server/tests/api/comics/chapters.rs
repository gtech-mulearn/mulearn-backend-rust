//! Chapters (#44-#50 and the unarchive route): who reads drafts and
//! archived chapters (H-Q8), who writes (H-Q5), the workflow, numbers and
//! slugs (W4-MUC-7, W4-MUC-8, W4-MUC-9, W4-MUC-17).

use axum::http::StatusCode;
use serde_json::json;

use super::comic_reads::{ADMINS, column, denied, field_errors, refused_token, run};
use super::{Cast, mark};

const ARCHIVED: &str = "Archived chapters cannot be edited.";

/// Asserts Django's 404 with this text.
#[track_caller]
pub(super) fn missing(res: &crate::common::Res, text: &str) {
    assert_eq!((res.status, res.general()), (StatusCode::NOT_FOUND, Some(text)), "{}", res.json);
    assert_eq!(res.json["statusCode"], 404, "{}", res.json);
}

/// Cast roles: 0 creator, 1 editor, 2 writer, 3 stranger, 4 Admins.
pub(super) const ROLES: &[&[&str]] = &[&[], &[], &[], &[], &[ADMINS]];

/// A comic of the creator (0) in `status`, with 1 as editor and 2 as writer.
pub(super) async fn crew(c: &Cast, status: &str) -> String {
    let comic = c.comic(0, status).await;
    c.contributor(&comic, 1, "editor").await;
    c.contributor(&comic, 2, "writer").await;
    comic
}

#[tokio::test]
async fn unpublished_chapters_show_to_members_only() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let published = c.chapter(&comic, 0, "2.00", "published").await;
    let draft = c.chapter(&comic, 0, "1.00", "draft").await;
    let archived = c.chapter(&comic, 0, "1.50", "archived").await;
    let list = format!("chapters/?comic_id={comic}");
    refused_token(&c.get(&list, None).await);
    c.get("chapters/", Some(3)).await.assert_bad("comic_id query parameter is required.");
    for who in [2, 3] {
        assert_eq!(column(&c.get(&list, Some(who)).await, "id"), std::slice::from_ref(&published), "H-Q8");
        missing(&c.get(&format!("chapters/{draft}/"), Some(who)).await, "Chapter not found.");
        missing(&c.get(&format!("chapters/{archived}/"), Some(who)).await, "Chapter not found.");
    }
    for who in [0, 1, 4] {
        let res = c.get(&list, Some(who)).await;
        assert_eq!(column(&res, "id"), [draft.clone(), archived.clone(), published.clone()], "W4-MUC-17: by number");
        assert_eq!(column(&res, "chapter_number"), ["1.00", "1.50", "2.00"]);
        c.get(&format!("chapters/{draft}/"), Some(who)).await.ok();
    }
    let res = c.get(&format!("{list}&status=draft"), Some(1)).await;
    assert_eq!(column(&res, "id"), std::slice::from_ref(&draft));
    let res = c.get(&format!("chapters/{published}/"), Some(3)).await;
    assert_eq!(res.general(), Some("Chapter \"Chapter 2.00\" retrieved successfully."));
    assert_eq!((&res.ok()["pages"], &res.ok()["created_by"]["id"]), (&json!([]), &json!(c.id(0))));
    let hidden = crew(&c, "draft").await;
    c.chapter(&hidden, 0, "1.00", "published").await;
    missing(&c.get(&format!("chapters/?comic_id={hidden}"), Some(3)).await, "Comic not found.");
    assert_eq!(column(&c.get(&format!("chapters/?comic_id={hidden}"), Some(1)).await, "chapter_number"), ["1.00"]);
    run(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&comic]).await;
    missing(&c.get(&format!("chapters/{published}/"), Some(0)).await, "Chapter not found.");
    missing(&c.get(&list, Some(0)).await, "Comic not found.");
    c.finish().await;
}

#[tokio::test]
async fn creators_and_editors_write_chapters() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let m = mark();
    let body = json!({"comic": comic, "title": format!("{m} One"), "chapter_number": "1"});
    refused_token(&c.json("POST", "chapters/", None, &body).await);
    for who in [2, 3] {
        denied(
            &c.json("POST", "chapters/", Some(who), &body).await,
            "You do not have permission to add a chapter to this comic.",
        );
    }
    c.json("POST", "chapters/", Some(1), &json!({"title": "x"})).await.assert_bad("comic is required.");
    missing(&c.json("POST", "chapters/", Some(1), &json!({"comic": "nope"})).await, "Comic not found.");
    let res = c.json("POST", "chapters/", Some(1), &body).await;
    let made = res.ok().clone();
    assert_eq!(res.general(), Some(format!("Chapter \"{m} One\" created successfully.").as_str()));
    assert_eq!(
        (&made["status"], &made["chapter_number"], &made["slug"]),
        (&json!("draft"), &json!("1.00"), &json!(format!("{m}-one")))
    );
    let id = made["id"].as_str().unwrap().to_owned();
    let taken = json!({"non_field_errors": ["The fields comic, chapter_number must make a unique set."]});
    field_errors(&c.json("POST", "chapters/", Some(0), &body).await, &taken);
    field_errors(
        &c.json("POST", "chapters/", Some(0), &json!({"comic": comic, "slug": "s"})).await,
        &json!({"slug": ["Unknown field."]}),
    );
    let two = json!({"comic": comic, "title": format!("{m} One"), "chapter_number": 2});
    assert_eq!(c.json("POST", "chapters/", Some(0), &two).await.ok()["slug"], format!("{m}-one-1"), "W4-MUC-8");
    let path = format!("chapters/{id}/");
    for who in [2, 3] {
        denied(
            &c.json("PATCH", &path, Some(who), &json!({"title": "x"})).await,
            "You do not have permission to edit this chapter.",
        );
    }
    let res = c.json("PATCH", &path, Some(1), &json!({"title": format!("{m} Renamed"), "description": "New."})).await;
    assert_eq!(res.general(), Some(format!("Chapter \"{m} Renamed\" updated successfully.").as_str()));
    assert_eq!((&res.ok()["slug"], &res.ok()["description"]), (&json!(format!("{m}-renamed")), &json!("New.")));
    field_errors(&c.json("PATCH", &path, Some(1), &json!({"chapter_number": "2.00"})).await, &taken);
    let other = c.comic(0, "published").await;
    let res = c.json("PATCH", &path, Some(0), &json!({"comic": other})).await;
    assert_eq!(
        (res.status, &res.json["message"]["comic"]),
        (StatusCode::BAD_REQUEST, &json!("Chapter parent comic cannot be modified."))
    );
    let page = c.page(&id, 0, 1, "comics/chapters/a.png").await;
    for who in [1, 2, 3] {
        denied(&c.bare("DELETE", &path, Some(who)).await, "Only the comic creator can delete this chapter.");
    }
    let res = c.bare("DELETE", &path, Some(4)).await;
    assert_eq!(
        (res.general(), &res.ok()["id"]),
        (Some(format!("Chapter \"{m} Renamed\" deleted successfully.").as_str()), &json!(id)),
        "H-Q5"
    );
    assert!(c.cell("chapter_page", "deleted_at", &page).await.is_some());
    missing(&c.get(&path, Some(0)).await, "Chapter not found.");
    missing(&c.json("PATCH", &path, Some(0), &json!({"title": "x"})).await, "Chapter not found.");
    c.finish().await;
}

#[tokio::test]
async fn the_chapter_workflow() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let id = c.chapter(&comic, 0, "1.00", "draft").await;
    let step = |s: &'static str| format!("chapters/{id}/{s}/");
    for who in [1, 2, 3] {
        denied(&c.bare("POST", &step("publish"), Some(who)).await, "Only the comic creator can publish this chapter.");
        denied(&c.bare("POST", &step("archive"), Some(who)).await, "Only the comic creator can archive this chapter.");
        denied(
            &c.bare("POST", &step("unarchive"), Some(who)).await,
            "Only the comic creator can unarchive this chapter.",
        );
    }
    c.bare("POST", &step("unarchive"), Some(0)).await.assert_bad("Only archived chapters can be unarchived.");
    let res = c.bare("POST", &step("publish"), Some(0)).await;
    assert_eq!(
        (res.general(), &res.ok()["status"]),
        (Some("Chapter \"Chapter 1.00\" published successfully."), &json!("published"))
    );
    assert!(c.cell("chapter", "published_at", &id).await.is_some());
    c.bare("POST", &step("publish"), Some(0)).await.assert_bad("Chapter is already published.");
    assert_eq!(c.bare("POST", &step("archive"), Some(4)).await.ok()["status"], "archived", "H-Q5");
    c.bare("POST", &step("archive"), Some(0)).await.assert_bad("Chapter is already archived.");
    c.bare("POST", &step("publish"), Some(0)).await.assert_bad("Archived chapters cannot be published.");
    denied(
        &c.json("PATCH", &format!("chapters/{id}/"), Some(3), &json!({"title": "x"})).await,
        "You do not have permission to edit this chapter.",
    );
    c.json("PATCH", &format!("chapters/{id}/"), Some(1), &json!({"title": "x"})).await.assert_bad(ARCHIVED);
    let res = c.bare("POST", &step("unarchive"), Some(4)).await;
    assert_eq!(
        (res.general(), &res.ok()["status"]),
        (Some("Chapter \"Chapter 1.00\" unarchived successfully."), &json!("draft")),
        "H-Q7"
    );
    assert_eq!(c.bare("POST", &step("archive"), Some(0)).await.ok()["status"], "archived");
    assert_eq!(c.bare("POST", &step("unarchive"), Some(0)).await.ok()["status"], "draft");
    c.json("PATCH", &format!("chapters/{id}/"), Some(1), &json!({"title": "Back"})).await.ok();
    run(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&comic]).await;
    missing(&c.bare("POST", &step("publish"), Some(0)).await, "Chapter not found.");
    missing(&c.bare("DELETE", &format!("chapters/{id}/"), Some(4)).await, "Chapter not found.");
    c.finish().await;
}

#[tokio::test]
async fn deleted_chapters_free_their_numbers() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let old = c.chapter(&comic, 0, "1.00", "draft").await;
    let kept = c.chapter(&comic, 0, "2.00", "draft").await;
    c.bare("DELETE", &format!("chapters/{old}/"), Some(0)).await.ok();
    let body = json!({"comic": comic, "title": "Again", "chapter_number": "1.00"});
    let again = c.json("POST", "chapters/", Some(1), &body).await;
    assert_eq!(again.ok()["chapter_number"], "1.00", "W4-MUC-7");
    assert_eq!(c.cell("chapter", "chapter_number", &old).await.as_deref(), Some("3.00"), "moved above the highest");
    c.bare("DELETE", &format!("chapters/{kept}/"), Some(0)).await.ok();
    let fresh = again.ok()["id"].as_str().unwrap().to_owned();
    let res = c.json("PATCH", &format!("chapters/{fresh}/"), Some(1), &json!({"chapter_number": 2})).await;
    assert_eq!(res.ok()["chapter_number"], "2.00", "W4-MUC-7 on an edit");
    assert_eq!(c.cell("chapter", "chapter_number", &kept).await.as_deref(), Some("4.00"));
    c.finish().await;
}
