//! Comic writes (#30, #32-#36): Admin creation, edits by the creator and
//! editors, soft deletes and the lifecycle steps (H-Q5, W4-MUC-3,
//! W4-MUC-8, W4-MUC-9, W4-MUC-11).

use axum::http::StatusCode;
use serde_json::json;

use super::comic_reads::{ADMINS, denied, field_errors, refused_token, run};
use super::{COMIC_ADMIN, Cast, mark};

const NO_LOGIN: &str = "Authentication credentials were not provided.";

/// Eight Malayalam digits from the mark's hex: a title with no slug.
fn non_latin(m: &str) -> String {
    m[3..].chars().map(|ch| char::from_u32(0x0D66 + ch.to_digit(16).unwrap() % 10).unwrap()).collect()
}

#[tokio::test]
async fn only_admins_create_comics() {
    // 0 Admins, 1 the creator named, 2 Comic Admin.
    let Some(c) = Cast::start(&[], &[&[ADMINS], &[], &[COMIC_ADMIN]]).await else { return };
    let m = mark();
    let body = json!({"title": format!(" {m} Night Shift "), "creator_muid": c.muid(1), "description": "d"});
    denied(&c.json("POST", "comics/", None, &body).await, NO_LOGIN);
    refused_token(&c.bad_token("POST", "comics/").await);
    for who in [1, 2] {
        denied(&c.json("POST", "comics/", Some(who), &body).await, "Only admins can create comics.");
    }
    let res = c.json("POST", "comics/", Some(0), &body).await;
    let made = res.ok().clone();
    assert_eq!(res.general(), Some(format!("Comic \"{m} Night Shift\" created successfully.").as_str()));
    assert_eq!((&made["status"], &made["slug"]), (&json!("draft"), &json!(format!("{m}-night-shift"))));
    assert_eq!((&made["created_by"]["id"], &made["updated_by"]["id"]), (&json!(c.id(1)), &json!(c.id(0))));
    assert_eq!((&made["genres"], &made["contributors"], &made["published_at"]), (&json!([]), &json!([]), &json!(null)));
    let again = c.json("POST", "comics/", Some(0), &body).await;
    assert_eq!(again.ok()["slug"], format!("{m}-night-shift-1"), "W4-MUC-8: the next free counter");
    let plain = json!({"title": non_latin(&m), "creator_muid": c.muid(1)});
    let res = c.json("POST", "comics/", Some(0), &plain).await;
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(res.response()["slug"], id[..8], "W4-MUC-8: no Latin text, the id's prefix");
    assert_eq!(c.cell("comic", "created_by", &id).await.as_deref(), Some(c.id(1)));
    c.finish().await;
}

#[tokio::test]
async fn create_errors_follow_the_serializer() {
    // 0 Admins, 1 the creator named.
    let Some(c) = Cast::start(&[], &[&[ADMINS], &[]]).await else { return };
    let post = |body: serde_json::Value| {
        let c = &c;
        async move { c.json("POST", "comics/", Some(0), &body).await }
    };
    field_errors(&post(json!({})).await, &json!({"title": ["This field is required."]}));
    field_errors(
        &post(json!({"title": "x"})).await,
        &json!({"creator_muid": ["This field is required when creating a comic."]}),
    );
    field_errors(
        &post(json!({"title": " ", "creator_muid": "nobody-w4c@mulearn"})).await,
        &json!({"title": ["This field may not be blank."], "creator_muid": ["No active user with muid \"nobody-w4c@mulearn\" found."]}),
    );
    field_errors(&post(json!({"title": "x", "slug": "y"})).await, &json!({"slug": ["Unknown field."]}));
    field_errors(
        &post(json!({"title": "x".repeat(151), "creator_muid": c.muid(1)})).await,
        &json!({"title": ["Ensure this field has no more than 150 characters."]}),
    );
    let cover = json!({"title": "x", "creator_muid": c.muid(1), "cover_image_key": "https://elsewhere.example/c.png"});
    field_errors(&post(cover).await, &json!({"cover_image_key": ["File must be an uploaded file, not a URL."]}));
    let res = c.t.json("POST", "muComics/comics/", c.tok(Some(0)), &json!(["x"])).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    c.finish().await;
}

#[tokio::test]
async fn edits_are_for_the_creator_and_editors() {
    // 0 creator, 1 editor, 2 writer, 3 stranger, 4 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[], &[], &[], &[ADMINS]]).await else { return };
    let m = mark();
    let comic = c.comic_with(0, "draft", &format!("{m} Old"), Some("x")).await;
    c.contributor(&comic, 1, "editor").await;
    c.contributor(&comic, 2, "writer").await;
    let path = format!("comics/{comic}/");
    let rename = json!({"title": format!("{m} New Name")});
    denied(&c.json("PATCH", &path, None, &rename).await, NO_LOGIN);
    refused_token(&c.bad_token("PATCH", &path).await);
    for who in [2, 3, 4] {
        denied(&c.json("PATCH", &path, Some(who), &rename).await, "You do not have permission to edit this comic.");
    }
    let res = c.json("PATCH", &path, Some(1), &rename).await;
    assert_eq!(res.ok()["slug"], format!("{m}-new-name"));
    assert_eq!(res.general(), Some(format!("Comic \"{m} New Name\" updated successfully.").as_str()));
    assert_eq!(res.response()["updated_by"]["id"], c.id(1));
    let res = c.json("PATCH", &path, Some(0), &json!({"description": null, "title": format!("{m} New Name")})).await;
    assert_eq!((&res.ok()["description"], &res.response()["slug"]), (&json!(null), &json!(format!("{m}-new-name"))));
    run(&c, "UPDATE comic SET cover_image_key = 'legacy/cover.png' WHERE id = ?", &[&comic]).await;
    let kept = c.json("PATCH", &path, Some(0), &json!({"cover_image_key": "legacy/cover.png"})).await;
    assert_eq!(kept.ok()["cover_image_key"], "legacy/cover.png", "W4-MUC-3: the stored cover may be sent again");
    let other = c.json("PATCH", &path, Some(0), &json!({"cover_image_key": "https://elsewhere.example/c.png"})).await;
    field_errors(&other, &json!({"cover_image_key": ["File must be an uploaded file, not a URL."]}));
    let cleared = c.json("PATCH", &path, Some(0), &json!({"cover_image_key": null})).await;
    assert_eq!(cleared.ok()["cover_image_key"], json!(null));
    field_errors(&c.json("PATCH", &path, Some(0), &json!({"slug": "x"})).await, &json!({"slug": ["Unknown field."]}));
    run(&c, "UPDATE comic SET status = 'archived' WHERE id = ?", &[&comic]).await;
    c.json("PATCH", &path, Some(1), &rename).await.assert_bad("Archived comics cannot be edited.");
    c.json("PATCH", "comics/no-such-comic/", Some(0), &rename).await.assert_bad("Comic not found.");
    assert_eq!(c.cell("comic", "title", &comic).await, Some(format!("{m} New Name")));
    c.finish().await;
}

#[tokio::test]
async fn deletes_are_soft_and_for_the_creator_or_admins() {
    // 0 creator, 1 editor, 2 Admins, 3 Comic Admin.
    let Some(c) = Cast::start(&[], &[&[], &[], &[ADMINS], &[COMIC_ADMIN]]).await else { return };
    let mine = c.comic(0, "published").await;
    let theirs = c.comic(0, "draft").await;
    c.contributor(&mine, 1, "editor").await;
    let path = format!("comics/{mine}/");
    denied(&c.bare("DELETE", &path, None).await, NO_LOGIN);
    for who in [1, 3] {
        denied(&c.bare("DELETE", &path, Some(who)).await, "Only the comic creator can delete this comic.");
    }
    let res = c.bare("DELETE", &path, Some(0)).await;
    assert_eq!(res.ok(), &json!({"id": mine}));
    let title = c.cell("comic", "title", &mine).await.unwrap();
    assert_eq!(res.general(), Some(format!("Comic \"{title}\" deleted successfully.").as_str()));
    assert!(c.cell("comic", "deleted_at", &mine).await.is_some(), "W4-MUC-9: soft");
    assert_eq!(c.cell("comic", "deleted_by", &mine).await.as_deref(), Some(c.id(0)));
    c.get(&path, Some(0)).await.assert_bad("Comic not found.");
    c.bare("DELETE", &path, Some(0)).await.assert_bad("Comic not found.");
    c.bare("DELETE", &format!("comics/{theirs}/"), Some(2)).await.ok();
    assert_eq!(c.cell("comic", "deleted_by", &theirs).await.as_deref(), Some(c.id(2)), "H-Q5: Admins delete");
    c.finish().await;
}

#[tokio::test]
async fn lifecycle_steps_are_for_the_creator_and_admins() {
    // 0 creator, 1 editor, 2 Admins, 3 Comic Admin.
    let Some(c) = Cast::start(&[], &[&[], &[], &[ADMINS], &[COMIC_ADMIN]]).await else { return };
    let m = mark();
    let comic = c.comic_with(0, "draft", &format!("{m} Steps"), None).await;
    c.contributor(&comic, 1, "editor").await;
    let step = |name: &str, who: usize| {
        let (c, path) = (&c, format!("comics/{comic}/{name}/"));
        async move { c.bare("POST", &path, Some(who)).await }
    };
    for name in ["publish", "archive", "unarchive"] {
        let path = format!("comics/{comic}/{name}/");
        assert_eq!(c.bare("POST", &path, None).await.status, StatusCode::FORBIDDEN, "{name}: login needed");
        for who in [1, 3] {
            denied(&step(name, who).await, &format!("Only the comic creator can {name} this comic."));
        }
    }
    step("publish", 0).await.assert_bad("Cannot publish: missing required fields: description.");
    step("unarchive", 0).await.assert_bad("Only archived comics can be unarchived.");
    run(&c, "UPDATE comic SET description = 'About it.' WHERE id = ?", &[&comic]).await;
    let res = step("publish", 0).await;
    assert_eq!(res.ok(), &json!({"id": comic, "status": "published"}));
    assert_eq!(res.general(), Some(format!("Comic \"{m} Steps\" published successfully.").as_str()));
    let published_at = c.cell("comic", "published_at", &comic).await;
    assert!(published_at.is_some());
    step("publish", 0).await.assert_bad("Comic is already published.");
    assert_eq!(step("archive", 2).await.ok(), &json!({"id": comic, "status": "archived"}), "H-Q5: Admins archive");
    assert_eq!(c.cell("comic", "updated_by", &comic).await.as_deref(), Some(c.id(2)));
    step("archive", 0).await.assert_bad("Comic is already archived.");
    step("publish", 2).await.assert_bad("Archived comics cannot be published. Unarchive it first.");
    let res = step("unarchive", 2).await;
    assert_eq!(res.ok(), &json!({"id": comic, "status": "draft"}));
    assert_eq!(res.general(), Some(format!("Comic \"{m} Steps\" unarchived successfully.").as_str()));
    assert_eq!(c.cell("comic", "published_at", &comic).await, published_at, "unarchive keeps published_at");
    step("archive", 0).await.ok();
    step("unarchive", 0).await.ok();
    c.bare("POST", "comics/no-such-comic/publish/", Some(2)).await.assert_bad("Comic not found.");
    c.finish().await;
}
