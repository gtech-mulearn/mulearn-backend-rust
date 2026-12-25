//! Comic reads (#29, #31): the list and the detail, who sees drafts and
//! archived comics (H-Q8, W4-MUC-2), filters, search and sort.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{COMIC_ADMIN, Cast, mark};
use crate::common::Res;

/// The Admins role title.
pub(super) const ADMINS: &str = "Admins";

/// Asserts Django's 403 with this text.
#[track_caller]
pub(super) fn denied(res: &Res, text: &str) {
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(text)), "{}", res.json);
    assert_eq!(res.json["statusCode"], 403, "{}", res.json);
}

/// Asserts a refused token (403/1000).
#[track_caller]
pub(super) fn refused_token(res: &Res) {
    assert_eq!((res.status, &res.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)), "{}", res.json);
}

/// Asserts a 400 whose general message is the serializer's `errors`.
#[track_caller]
pub(super) fn field_errors(res: &Res, errors: &Value) {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(res.json["message"]["general"], json!([errors]), "{}", res.json);
    assert_eq!(res.json["statusCode"], 400);
}

/// The `key` of every row of a page.
#[track_caller]
pub(super) fn column(res: &Res, key: &str) -> Vec<String> {
    res.ok()["data"].as_array().unwrap().iter().map(|r| r[key].as_str().unwrap().to_owned()).collect()
}

/// Runs `sql` with these text arguments.
pub(super) async fn run(c: &Cast, sql: &str, args: &[&str]) {
    args.iter()
        .fold(sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())), |q, a| q.bind((*a).to_owned()))
        .execute(c.pool())
        .await
        .unwrap();
}

/// Links `genre` to `comic` directly, made by the `by`-th account.
pub(super) async fn link_genre(c: &Cast, comic: &str, genre: &str, by: usize) {
    let id = uuid::Uuid::new_v4().to_string();
    let sql = "INSERT INTO comic_genre_link (id, comic_id, genre_id, created_by, created_at) \
               VALUES (?, ?, ?, ?, UTC_TIMESTAMP())";
    run(c, sql, &[&id, comic, genre, c.id(by)]).await;
}

#[tokio::test]
async fn drafts_and_archived_comics_show_to_their_members_only() {
    // 0 creator, 1 editor, 2 writer, 3 stranger, 4 Comic Admin, 5 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[], &[], &[], &[COMIC_ADMIN], &[ADMINS]]).await else { return };
    let m = mark();
    let published = c.comic_with(0, "published", &format!("{m} pub"), Some("x")).await;
    let draft = c.comic_with(0, "draft", &format!("{m} draft"), Some("x")).await;
    let archived = c.comic_with(0, "archived", &format!("{m} arch"), Some("x")).await;
    let gone = c.comic_with(0, "published", &format!("{m} gone"), Some("x")).await;
    run(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&gone]).await;
    for comic in [&draft, &archived] {
        c.contributor(comic, 1, "editor").await;
        c.contributor(comic, 2, "writer").await;
    }
    let list = format!("comics/?search={m}&sortBy=title");
    let everything = [format!("{m} arch"), format!("{m} draft"), format!("{m} pub")];
    for (who, seen) in [
        (None, &everything[2..]),
        (Some(2), &everything[2..]),
        (Some(3), &everything[2..]),
        (Some(4), &everything[2..]),
        (Some(0), &everything[..]),
        (Some(1), &everything[..]),
        (Some(5), &everything[..]),
    ] {
        assert_eq!(column(&c.get(&list, who).await, "title"), seen, "{who:?}");
        for (comic, title) in [(&draft, "draft"), (&archived, "arch")] {
            let res = c.get(&format!("comics/{comic}/"), who).await;
            if seen.len() == 3 {
                res.ok();
                assert_eq!(res.general(), Some(format!("Comic \"{m} {title}\" retrieved successfully.").as_str()));
            } else {
                res.assert_bad("Comic not found.");
            }
        }
    }
    assert_eq!(c.get(&format!("comics/{published}/"), None).await.ok()["id"], published.as_str());
    c.get(&format!("comics/{gone}/"), Some(5)).await.assert_bad("Comic not found.");
    c.get("comics/no-such-comic/", Some(5)).await.assert_bad("Comic not found.");
    refused_token(&c.bad_token("GET", "comics/").await);
    refused_token(&c.bad_token("GET", &format!("comics/{published}/")).await);
    c.finish().await;
}

#[tokio::test]
async fn the_list_filters_by_status_genre_and_search() {
    // 0 creator, 1 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[ADMINS]]).await else { return };
    let m = mark();
    let alpha = c.comic_with(0, "published", &format!("{m} Alpha"), Some("x")).await;
    c.comic_with(0, "draft", &format!("{m} Beta"), Some("x")).await;
    let zeta = c.comic_with(0, "published", &format!("{m} Zeta"), Some("x")).await;
    let on = c.genre(1, &format!("{m} on"), true).await;
    let off = c.genre(1, &format!("{m} off"), false).await;
    link_genre(&c, &alpha, &on, 1).await;
    link_genre(&c, &zeta, &off, 1).await;
    let (on_slug, off_slug) =
        (c.cell("genre", "slug", &on).await.unwrap(), c.cell("genre", "slug", &off).await.unwrap());
    let cast = &c;
    let titles = |rest: &str, who: Option<usize>| {
        let path = format!("comics/?search={m}&sortBy=title{rest}");
        async move { column(&cast.get(&path, who).await, "title") }
    };
    let names = |list: &[&str]| list.iter().map(|t| format!("{m} {t}")).collect::<Vec<_>>();
    assert_eq!(titles(&format!("&genre={on_slug}"), None).await, names(&["Alpha"]));
    assert_eq!(titles(&format!("&genre=%20,{on_slug}%20,"), None).await, names(&["Alpha"]));
    assert!(titles(&format!("&genre={off_slug}"), Some(1)).await.is_empty(), "inactive genres match nothing");
    assert_eq!(titles("&status=draft", None).await, names(&["Alpha", "Zeta"]), "anonymous: status ignored");
    assert_eq!(titles("&status=draft", Some(1)).await, names(&["Beta"]));
    assert_eq!(titles("&status=", Some(1)).await, names(&["Alpha", "Beta", "Zeta"]));
    c.get("comics/?status=Draft", Some(1)).await.assert_bad("Invalid status. Allowed: draft, published, archived.");
    assert_eq!(titles("&sortBy=-title", Some(1)).await.len(), 3);
    let path = format!("comics/?search={m}&sortBy=-title");
    assert_eq!(column(&c.get(&path, Some(1)).await, "title"), names(&["Zeta", "Beta", "Alpha"]));
    let mut ids = column(&c.get(&format!("comics/?search={m}"), Some(1)).await, "id");
    let by_id = ids.clone();
    ids.sort();
    assert_eq!(by_id, ids, "without sortBy the order is by id");
    let path = format!("comics/?search={}", m.to_uppercase());
    assert_eq!(c.get(&path, None).await.ok()["pagination"]["count"], 2, "search ignores case");
    c.finish().await;
}

#[tokio::test]
async fn rows_carry_people_and_active_genres() {
    // 0 creator, 1 editor, 2 Admins.
    let Some(c) = Cast::start(&[], &[&[], &[], &[ADMINS]]).await else { return };
    let m = mark();
    let comic = c.comic_with(0, "published", &format!("{m} Rows"), None).await;
    let on = c.genre(2, &format!("{m} on"), true).await;
    let off = c.genre(2, &format!("{m} off"), false).await;
    link_genre(&c, &comic, &on, 2).await;
    link_genre(&c, &comic, &off, 2).await;
    let link = c.contributor(&comic, 1, "editor").await;
    let one = c.get(&format!("comics/{comic}/"), None).await;
    let row = one.ok();
    assert_eq!(
        row["genres"],
        json!([{"id": on, "name": format!("{m} on"), "slug": c.cell("genre", "slug", &on).await}])
    );
    assert_eq!(row["contributors"][0]["id"], link.as_str());
    assert_eq!(row["contributors"][0]["contributor_type"], "editor");
    assert_eq!(row["contributors"][0]["user"]["muid"], c.muid(1));
    assert_eq!(row["created_by"]["muid"], c.muid(0));
    assert_eq!(row["updated_by"]["id"], c.id(0));
    assert_eq!((row["description"].clone(), row["status"].clone()), (Value::Null, json!("published")));
    let listed = c.get(&format!("comics/?search={m}"), None).await;
    let item = &listed.ok()["data"][0];
    assert_eq!(item["genres"], row["genres"]);
    assert_eq!(item["contributors"], row["contributors"]);
    assert!(item.get("description").is_none() && item.get("updated_by").is_none(), "{item}");
    c.finish().await;
}

#[tokio::test]
async fn nested_lists_follow_the_link_order() {
    // 0, 1, 2 contributors; 0 makes the genres.
    let Some(c) = Cast::start(&[], &[&[], &[], &[]]).await else { return };
    let m = mark();
    let comic = c.comic_with(0, "published", &format!("{m} Links"), None).await;
    let sorted = |n: usize| {
        let mut ids: Vec<String> = (0..n).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        ids.sort();
        ids
    };
    // Link ids rise while user ids and contributor types fall, so neither
    // of those orders matches the link order.
    let mut users = vec![c.id(0), c.id(1), c.id(2)];
    users.sort_unstable_by(|a, b| b.cmp(a));
    let links = sorted(3);
    let sql = "INSERT INTO comic_contributor_link (id, comic_id, user_id, contributor_type, created_by, created_at) \
               VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP())";
    for ((link, user), kind) in links.iter().zip(&users).zip(["editor", "writer", "creator"]) {
        run(&c, sql, &[link, &comic, user, kind, user]).await;
    }
    let mut genres = vec![c.genre(0, &format!("{m} g1"), true).await, c.genre(0, &format!("{m} g2"), true).await];
    genres.sort_unstable_by(|a, b| b.cmp(a));
    let sql = "INSERT INTO comic_genre_link (id, comic_id, genre_id, created_by, created_at) \
               VALUES (?, ?, ?, ?, UTC_TIMESTAMP())";
    for (link, genre) in sorted(2).iter().zip(&genres) {
        run(&c, sql, &[link, &comic, genre, c.id(0)]).await;
    }
    let ids =
        |v: &Value| v.as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let one = c.get(&format!("comics/{comic}/"), None).await;
    assert_eq!(ids(&one.ok()["contributors"]), links, "contributors by link id");
    assert_eq!(ids(&one.ok()["genres"]), genres, "genres by link id");
    let listed = c.get(&format!("comics/?search={m}"), None).await;
    let item = &listed.ok()["data"][0];
    assert_eq!((ids(&item["contributors"]), ids(&item["genres"])), (links, genres));
    c.finish().await;
}
