//! Genres (#23-#28): anyone reads the active ones, Admins read every genre
//! and write them (W4-MUC-8, W4-MUC-13).

use axum::http::StatusCode;
use serde_json::json;

use super::comic_reads::{ADMINS, column, denied, field_errors, refused_token};
use super::{COMIC_ADMIN, Cast, mark};

#[tokio::test]
async fn inactive_genres_show_to_admins_only() {
    // 0 Admins, 1 plain, 2 Comic Admin.
    let Some(c) = Cast::start(&[], &[&[ADMINS], &[], &[COMIC_ADMIN]]).await else { return };
    let m = mark();
    let on = c.genre(0, &format!("{m} on"), true).await;
    let off = c.genre(0, &format!("{m} off"), false).await;
    let names = |list: &[&str]| list.iter().map(|n| format!("{m} {n}")).collect::<Vec<_>>();
    let list = |rest: &str| format!("comics/genres/?search={m}&sortBy=name{rest}");
    for who in [None, Some(1), Some(2)] {
        assert_eq!(column(&c.get(&list(""), who).await, "name"), names(&["on"]), "{who:?}");
        assert_eq!(column(&c.get(&list("&is_active=false"), who).await, "name"), names(&["on"]), "{who:?}");
        c.get(&format!("comics/genres/{off}/"), who).await.assert_bad("Genre not found.");
    }
    assert_eq!(column(&c.get(&list(""), Some(0)).await, "name"), names(&["off", "on"]));
    assert_eq!(column(&c.get(&list("&is_active=FALSE"), Some(0)).await, "name"), names(&["off"]));
    assert_eq!(column(&c.get(&list("&is_active=true"), Some(0)).await, "name"), names(&["on"]));
    let path = format!("comics/genres/?search={m}&sortBy=-name");
    assert_eq!(column(&c.get(&path, Some(0)).await, "name"), names(&["on", "off"]));
    let bad = c.get(&list("&is_active=maybe"), Some(0)).await;
    bad.assert_bad("Invalid value for is_active. Use true or false.");
    let res = c.get(&format!("comics/genres/{off}/"), Some(0)).await;
    let row = res.ok();
    assert_eq!((&row["id"], &row["is_active"]), (&json!(off), &json!(false)));
    assert!(row["created_at"].is_string() && row["updated_at"].is_string() && row["slug"].is_string(), "{row}");
    assert_eq!(res.general(), Some(format!("Genre \"{m} off\" retrieved successfully.").as_str()));
    assert_eq!(c.get(&format!("comics/genres/{on}/"), None).await.ok()["name"], format!("{m} on"));
    c.get("comics/genres/no-such-genre/", Some(0)).await.assert_bad("Genre not found.");
    refused_token(&c.bad_token("GET", "comics/genres/").await);
    refused_token(&c.bad_token("GET", &format!("comics/genres/{on}/")).await);
    c.finish().await;
}

#[tokio::test]
async fn admins_create_genres_with_free_slugs() {
    // 0 Admins, 1 plain, 2 Comic Admin.
    let Some(c) = Cast::start(&[], &[&[ADMINS], &[], &[COMIC_ADMIN]]).await else { return };
    let m = mark();
    let body = json!({"name": format!("  {m} Sci Fi ")});
    denied(&c.json("POST", "comics/genres/", None, &body).await, "Only admins can create genres.");
    refused_token(&c.bad_token("POST", "comics/genres/").await);
    for who in [1, 2] {
        denied(&c.json("POST", "comics/genres/", Some(who), &body).await, "Only admins can create genres.");
    }
    let res = c.json("POST", "comics/genres/", Some(0), &body).await;
    let made = res.ok().clone();
    assert_eq!((&made["name"], &made["slug"]), (&json!(format!("{m} Sci Fi")), &json!(format!("{m}-sci-fi"))));
    assert_eq!(made["is_active"], true);
    assert_eq!(res.general(), Some(format!("Genre \"{m} Sci Fi\" created successfully.").as_str()));
    let id = made["id"].as_str().unwrap();
    assert_eq!(c.cell("genre", "created_by", id).await.as_deref(), Some(c.id(0)));
    let next = c.json("POST", "comics/genres/", Some(0), &json!({"name": format!("{m} Sci-Fi")})).await;
    assert_eq!(next.ok()["slug"], format!("{m}-sci-fi-1"), "W4-MUC-8: the next free counter");
    let digits: String =
        m[3..].chars().map(|ch| char::from_u32(0x0D66 + ch.to_digit(16).unwrap() % 10).unwrap()).collect();
    let plain = c.json("POST", "comics/genres/", Some(0), &json!({"name": format!("ക{digits}")})).await;
    let plain_id = plain.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(plain.response()["slug"], plain_id[..8], "W4-MUC-8: no Latin text, the id's prefix");
    let taken = json!({"name": ["genre with this name already exists."]});
    field_errors(&c.json("POST", "comics/genres/", Some(0), &json!({"name": format!("{m} SCI FI")})).await, &taken);
    for (sent, errors) in [
        (json!({}), json!({"name": ["This field is required."]})),
        (json!({"name": "  "}), json!({"name": ["This field may not be blank."]})),
        (json!({"name": null}), json!({"name": ["This field may not be null."]})),
        (json!({"name": "x".repeat(76)}), json!({"name": ["Ensure this field has no more than 75 characters."]})),
        (json!({"name": "x", "slug": "y"}), json!({"slug": ["Unknown field."]})),
    ] {
        field_errors(&c.json("POST", "comics/genres/", Some(0), &sent).await, &errors);
    }
    c.finish().await;
}

#[tokio::test]
async fn admins_rename_deactivate_and_reinstate_genres() {
    // 0 Admins, 1 plain, 2 Comic Admin.
    let Some(c) = Cast::start(&[], &[&[ADMINS], &[], &[COMIC_ADMIN]]).await else { return };
    let m = mark();
    let genre = c.genre(0, &format!("{m} Old"), true).await;
    let other = c.genre(0, &format!("{m} Other"), true).await;
    let path = format!("comics/genres/{genre}/");
    let rename = json!({"name": format!("{m} Space Opera")});
    for who in [None, Some(1), Some(2)] {
        denied(&c.json("PATCH", &path, who, &rename).await, "Only admins can update genres.");
        denied(&c.bare("DELETE", &path, who).await, "Only admins can deactivate genres.");
    }
    let res = c.json("PATCH", &path, Some(0), &rename).await;
    assert_eq!(res.ok()["slug"], format!("{m}-space-opera"));
    assert_eq!(res.general(), Some(format!("Genre \"{m} Space Opera\" updated successfully.").as_str()));
    let same = c.json("PATCH", &path, Some(0), &json!({})).await;
    assert_eq!((&same.ok()["name"], &same.response()["slug"]), (&rename["name"], &json!(format!("{m}-space-opera"))));
    let taken = json!({"name": [ "genre with this name already exists."]});
    field_errors(&c.json("PATCH", &path, Some(0), &json!({"name": format!("{m} other")})).await, &taken);
    c.json("PATCH", "comics/genres/no-such-genre/", Some(0), &rename).await.assert_bad("Genre not found.");
    let res = c.bare("DELETE", &path, Some(0)).await;
    assert_eq!(res.ok(), &json!({"id": genre, "is_active": false}));
    assert_eq!(res.general(), Some(format!("Genre \"{m} Space Opera\" deactivated successfully.").as_str()));
    c.bare("DELETE", &path, Some(0)).await.assert_bad(&format!("Genre \"{m} Space Opera\" is already inactive."));
    let reinstate = format!("comics/genres/{genre}/reinstate/");
    assert_eq!(c.bare("POST", &reinstate, None).await.status, StatusCode::FORBIDDEN);
    for who in [1, 2] {
        denied(&c.bare("POST", &reinstate, Some(who)).await, "You do not have the required role to access this page.");
    }
    let res = c.bare("POST", &reinstate, Some(0)).await;
    assert_eq!(res.ok(), &json!({"id": genre, "is_active": true}));
    assert_eq!(res.general(), Some(format!("Genre \"{m} Space Opera\" reinstated successfully.").as_str()));
    c.bare("POST", &reinstate, Some(0)).await.assert_bad(&format!("Genre \"{m} Space Opera\" is already active."));
    assert_eq!(c.cell("genre", "updated_by", &other).await.as_deref(), Some(c.id(0)));
    c.finish().await;
}
