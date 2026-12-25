//! Contributors (#37-#40) and comic genre links (#41-#42): the list follows
//! the comic's visibility (H-Q8, W4-MUC-2); the creator or Admins manage
//! contributors; the creator, editors or Admins manage genres.

use axum::http::StatusCode;
use serde_json::json;

use super::comic_reads::{ADMINS, column, denied, field_errors, refused_token, run};
use super::{COMIC_ADMIN, Cast, mark};

const NO_LOGIN: &str = "Authentication credentials were not provided.";

#[tokio::test]
async fn contributor_lists_follow_the_comic() {
    // 0 creator, 1 editor, 2 writer, 3 stranger, 4 Comic Admin, 5 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[], &[], &[], &[COMIC_ADMIN], &[ADMINS]]).await else { return };
    let m = mark();
    let draft = c.comic_with(0, "draft", &format!("{m} Draft"), Some("x")).await;
    let published = c.comic_with(0, "published", &format!("{m} Out"), Some("x")).await;
    let editor = c.contributor(&draft, 1, "editor").await;
    let writer = c.contributor(&draft, 2, "writer").await;
    let artist = c.contributor(&draft, 2, "artist").await;
    c.contributor(&published, 2, "colorist").await;
    let path = format!("comics/{draft}/contributors/");
    for who in [None, Some(2), Some(3), Some(4)] {
        c.get(&path, who).await.assert_bad("Comic not found.");
    }
    for who in [0, 1, 5] {
        assert_eq!(c.get(&path, Some(who)).await.ok()["pagination"]["count"], 3, "{who}");
    }
    let res = c.get(&format!("{path}?role=editor"), Some(0)).await;
    let row = &res.ok()["data"][0];
    assert_eq!(
        row,
        &json!({"contributor_id": editor, "user_id": c.id(1), "role": "editor", "name": "Throwaway",
                "comic_name": format!("{m} Draft")})
    );
    assert_eq!(
        column(&c.get(&format!("{path}?sortBy=role"), Some(0)).await, "contributor_id"),
        [writer, artist, editor]
    );
    let by_id = column(&c.get(&path, Some(0)).await, "contributor_id");
    let mut sorted = by_id.clone();
    sorted.sort();
    assert_eq!(by_id, sorted, "without sortBy the order is by id");
    assert_eq!(c.get(&format!("{path}?search=ART"), Some(0)).await.ok()["pagination"]["count"], 1);
    assert_eq!(c.get(&format!("{path}?role=&role=WRITER"), Some(0)).await.ok()["pagination"]["count"], 1);
    assert_eq!(c.get(&format!("{path}?role="), Some(0)).await.ok()["pagination"]["count"], 3);
    let out = format!("comics/{published}/contributors/");
    assert_eq!(column(&c.get(&out, None).await, "role"), ["colorist"]);
    run(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&published]).await;
    c.get(&out, Some(5)).await.assert_bad("Comic not found.");
    refused_token(&c.bad_token("GET", &path).await);
    c.finish().await;
}

#[tokio::test]
async fn the_creator_or_admins_add_contributors() {
    // 0 creator, 1 editor, 2 the account added, 3 Comic Admin, 4 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[], &[], &[COMIC_ADMIN], &[ADMINS]]).await else { return };
    let comic = c.comic(0, "draft").await;
    c.contributor(&comic, 1, "editor").await;
    let path = format!("comics/{comic}/contributors/");
    let add = json!({"muid": c.muid(2), "role": "writer"});
    denied(&c.json("POST", &path, None, &add).await, NO_LOGIN);
    refused_token(&c.bad_token("POST", &path).await);
    for who in [1, 3] {
        denied(
            &c.json("POST", &path, Some(who), &add).await,
            "Only the comic creator or an admin can add contributors.",
        );
    }
    let res = c.json("POST", &path, Some(0), &add).await;
    res.ok();
    assert_eq!(res.general(), Some(format!("writer {} added successfully.", c.muid(2)).as_str()));
    c.json("POST", &path, Some(0), &add).await.assert_bad("Contributor with this role already exists.");
    let admin_add = json!({"muid": format!(" {} ", c.muid(2)), "role": "artist"});
    c.json("POST", &path, Some(4), &admin_add).await.ok();
    let roles: Vec<String> = sqlx::query_scalar(
        "SELECT CAST(contributor_type AS CHAR) FROM comic_contributor_link WHERE comic_id = ? AND user_id = ? ORDER BY 1",
    )
    .bind(&comic)
    .bind(c.id(2))
    .fetch_all(c.pool())
    .await
    .unwrap();
    assert_eq!(roles, ["artist", "writer"]);
    for (sent, errors) in [
        (json!({}), json!({"muid": ["This field is required."], "role": ["This field is required."]})),
        (
            json!({"muid": "nobody-w4c@mulearn", "role": "creator"}),
            json!({"muid": ["No Active user with muid \"nobody-w4c@mulearn\" not found."], "role": ["\"creator\" is not a valid choice."]}),
        ),
        (
            json!({"muid": " ", "role": null}),
            json!({"muid": ["This field may not be blank."], "role": ["This field may not be null."]}),
        ),
        (json!({"muid": c.muid(2), "role": "Writer"}), json!({"role": ["\"Writer\" is not a valid choice."]})),
        (json!({"muid": c.muid(2), "role": "editor", "x": 1}), json!({"x": ["Unknown field."]})),
    ] {
        field_errors(&c.json("POST", &path, Some(0), &sent).await, &errors);
    }
    c.json("POST", "comics/no-such-comic/contributors/", Some(4), &add).await.assert_bad("Comic not found.");
    c.finish().await;
}

#[tokio::test]
async fn the_creator_or_admins_change_and_remove_contributors() {
    // 0 creator, 1 editor, 2 writer, 3 Comic Admin, 4 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[], &[], &[COMIC_ADMIN], &[ADMINS]]).await else { return };
    let comic = c.comic(0, "published").await;
    let elsewhere = c.comic(0, "published").await;
    c.contributor(&comic, 1, "editor").await;
    let writer = c.contributor(&comic, 2, "writer").await;
    c.contributor(&comic, 2, "artist").await;
    let path = format!("comics/{comic}/contributors/{writer}/");
    let change = json!({"role": "colorist"});
    assert_eq!(c.json("PATCH", &path, None, &change).await.status, StatusCode::FORBIDDEN);
    for who in [1, 2, 3] {
        denied(
            &c.json("PATCH", &path, Some(who), &change).await,
            "Only the comic creator or an admin can update contributors.",
        );
        denied(
            &c.bare("DELETE", &path, Some(who)).await,
            "Only the comic creator or an admin can remove contributors.",
        );
    }
    let res = c.json("PATCH", &path, Some(0), &change).await;
    res.ok();
    assert_eq!(res.general(), Some(format!("colorist {} updated.", c.muid(2)).as_str()));
    assert_eq!(c.cell("comic_contributor_link", "contributor_type", &writer).await.as_deref(), Some("colorist"));
    let held = c.json("PATCH", &path, Some(4), &json!({"role": "artist"})).await;
    held.assert_bad("Contributor with this role already exists.");
    field_errors(&c.json("PATCH", &path, Some(0), &json!({})).await, &json!({"role": ["This field is required."]}));
    field_errors(
        &c.json("PATCH", &path, Some(0), &json!({"role": "x", "muid": "y"})).await,
        &json!({"muid": ["Unknown field."]}),
    );
    let wrong = format!("comics/{elsewhere}/contributors/{writer}/");
    c.json("PATCH", &wrong, Some(0), &change).await.assert_bad("Contributor not found.");
    c.bare("DELETE", &wrong, Some(0)).await.assert_bad("Contributor not found.");
    let res = c.bare("DELETE", &path, Some(4)).await;
    res.ok();
    assert_eq!(res.general(), Some(format!("colorist {} removed.", c.muid(2)).as_str()));
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM comic_contributor_link WHERE id = ?")
        .bind(&writer)
        .fetch_one(c.pool())
        .await
        .unwrap();
    assert_eq!(left, 0, "the link row is deleted");
    c.bare("DELETE", &path, Some(0)).await.assert_bad("Contributor not found.");
    c.bare("DELETE", "comics/no-such-comic/contributors/x/", Some(0)).await.assert_bad("Comic not found.");
    c.finish().await;
}

#[tokio::test]
async fn creators_editors_and_admins_manage_genre_links() {
    // 0 creator, 1 editor, 2 writer, 3 Comic Admin, 4 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[], &[], &[COMIC_ADMIN], &[ADMINS]]).await else { return };
    let m = mark();
    let comic = c.comic_with(0, "draft", &format!("{m} Links"), Some("x")).await;
    c.contributor(&comic, 1, "editor").await;
    c.contributor(&comic, 2, "writer").await;
    let (on, second, off) = (
        c.genre(4, &format!("{m} on"), true).await,
        c.genre(4, &format!("{m} two"), true).await,
        c.genre(4, &format!("{m} off"), false).await,
    );
    let path = format!("comics/{comic}/genres/");
    let refusal = "Only the comic creator, assigned editor, or an Admin can manage genres for this comic.";
    assert_eq!(c.json("POST", &path, None, &json!({"genre_id": on})).await.status, StatusCode::FORBIDDEN);
    for who in [2, 3] {
        denied(&c.json("POST", &path, Some(who), &json!({"genre_id": on})).await, refusal);
    }
    let res = c.json("POST", &path, Some(1), &json!({"genre_id": on})).await;
    let link = res.ok()["link_id"].as_str().unwrap().to_owned();
    let slug = c.cell("genre", "slug", &on).await;
    assert_eq!(res.response()["genre"], json!({"id": on, "name": format!("{m} on"), "slug": slug}));
    assert_eq!(res.general(), Some(format!("Genre \"{m} on\" assigned to comic \"{m} Links\" successfully.").as_str()));
    assert_eq!(c.cell("comic_genre_link", "created_by", &link).await.as_deref(), Some(c.id(1)));
    c.json("POST", &path, Some(4), &json!({"genre_id": second})).await.ok();
    for (sent, errors) in [
        (json!({"genre_id": on}), json!({"genre_id": ["This genre is already assigned to the comic."]})),
        (json!({"genre_id": off}), json!({"genre_id": ["Cannot assign an inactive genre."]})),
        (json!({"genre_id": "nope"}), json!({"genre_id": ["Genre with id 'nope' not found."]})),
        (json!({}), json!({"genre_id": ["This field is required."]})),
        (json!({"genre_id": on, "x": 1}), json!({"x": ["Unknown field."]})),
    ] {
        field_errors(&c.json("POST", &path, Some(0), &sent).await, &errors);
    }
    c.json("POST", "comics/no-such-comic/genres/", Some(4), &json!({"genre_id": on}))
        .await
        .assert_bad("Comic not found.");
    let gone = format!("{path}{link}/");
    assert_eq!(c.bare("DELETE", &gone, None).await.status, StatusCode::FORBIDDEN);
    for who in [2, 3] {
        denied(&c.bare("DELETE", &gone, Some(who)).await, refusal);
    }
    let res = c.bare("DELETE", &gone, Some(0)).await;
    assert_eq!(res.ok(), &json!({"link_id": link}));
    assert_eq!(
        res.general(),
        Some(format!("Genre \"{m} on\" removed from comic \"{m} Links\" successfully.").as_str())
    );
    c.bare("DELETE", &gone, Some(4)).await.assert_bad("Genre link not found for this comic.");
    let missing = "comics/no-such-comic/genres/x/";
    c.bare("DELETE", missing, Some(4)).await.assert_bad("Comic no-such-comic not found.");
    let genres = c.get(&format!("comics/{comic}/"), Some(0)).await;
    assert_eq!(column_of(&genres.ok()["genres"]), [format!("{m} two")]);
    c.finish().await;
}

/// The `name` of each genre in `list`.
fn column_of(list: &serde_json::Value) -> Vec<String> {
    list.as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap().to_owned()).collect()
}
