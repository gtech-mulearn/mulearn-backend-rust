//! Chapter pages (#51-#56): who reads them (H-Q8), who writes them, own
//! file keys (W4-MUC-3), the fixed chapter (W4-MUC-1), reorder (W4-MUC-6),
//! reused numbers (W4-MUC-7) and the register cap (W4-MUC-3).

use serde_json::{Value, json};

use super::Cast;
use super::chapters::{ROLES, crew, missing};
use super::comic_reads::{column, denied, field_errors, refused_token, run};
use super::uploads::{files, store};

const ARCHIVED: &str = "Archived chapters cannot be edited.";
const NOT_UPLOADED: &str = "File key must be an uploaded file.";
const A_URL: &str = "File must be an uploaded file, not a URL.";

/// The absolute URL a stored key renders as.
fn url(key: &str) -> String {
    format!("http://media.test/muback-media/{key}")
}

/// Soft-deletes the page `id` directly.
async fn drop_page(c: &Cast, id: &str) {
    run(c, "UPDATE chapter_page SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[id]).await;
}

/// The stored numbers of these pages.
async fn numbers(c: &Cast, ids: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        out.push(c.cell("chapter_page", "page_number", id).await.unwrap());
    }
    out
}

/// A reorder body.
fn orders(items: &[(&str, Value)]) -> Value {
    json!({"page_orders": items.iter().map(|(id, n)| json!({"id": id, "page_number": n})).collect::<Vec<_>>()})
}

#[tokio::test]
async fn pages_show_where_their_chapter_shows() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let draft = c.chapter(&comic, 0, "1.00", "draft").await;
    let open = c.chapter(&comic, 0, "2.00", "published").await;
    c.page(&draft, 0, 1, "comics/chapters/d.png").await;
    let second = c.page(&open, 0, 2, "comics/chapters/b.png").await;
    let first = c.page(&open, 0, 1, "comics/chapters/a.png").await;
    let gone = c.page(&open, 0, 3, "comics/chapters/c.png").await;
    drop_page(&c, &gone).await;
    let pages = |ch: &str| format!("chapters/{ch}/pages/");
    refused_token(&c.get(&pages(&open), None).await);
    for who in [2, 3] {
        missing(&c.get(&pages(&draft), Some(who)).await, "Chapter not found.");
    }
    for who in [0, 1, 4] {
        assert_eq!(c.get(&pages(&draft), Some(who)).await.ok()["data"].as_array().unwrap().len(), 1, "H-Q8");
    }
    let res = c.get(&pages(&open), Some(3)).await;
    assert_eq!(column(&res, "id"), [first.clone(), second.clone()], "W4-MUC-17: by number");
    let row = &res.ok()["data"][0];
    assert_eq!(
        (&row["chapter"], &row["page_number"], &row["image_key"]),
        (&json!(open), &json!(1), &json!(url("comics/chapters/a.png")))
    );
    let mut keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["chapter", "created_at", "id", "image_key", "page_number"]);
    run(&c, "UPDATE comic SET deleted_at = UTC_TIMESTAMP() WHERE id = ?", &[&comic]).await;
    missing(&c.get(&pages(&open), Some(0)).await, "Chapter not found.");
    missing(
        &c.json("PATCH", &format!("chapters/pages/{first}/"), Some(0), &json!({"page_number": 5})).await,
        "Page not found.",
    );
    c.finish().await;
}

#[tokio::test]
async fn editors_add_edit_and_delete_pages() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let ch = c.chapter(&comic, 0, "1.00", "draft").await;
    let elsewhere = c.chapter(&comic, 0, "2.00", "draft").await;
    let mine = files(&c, 1, 3).await;
    let theirs = files(&c, 0, 1).await;
    let unwritten = store(&c).new_key(c.id(1), platform::media::Format::Png).unwrap();
    let add = format!("chapters/{ch}/pages/");
    let body = |n: u32, key: &str| json!({"page_number": n, "image_key": key});
    for who in [2, 3] {
        denied(
            &c.json("POST", &add, Some(who), &body(1, &mine[0])).await,
            "You do not have permission to add a page to this chapter.",
        );
    }
    for (key, text) in
        [(theirs[0].as_str(), NOT_UPLOADED), (unwritten.as_str(), NOT_UPLOADED), ("https://cdn.example/x.png", A_URL)]
    {
        field_errors(&c.json("POST", &add, Some(1), &body(1, key)).await, &json!({"image_key": [text]}));
    }
    let not_positive = json!({"page_number": ["Page number must be a positive integer starting from 1."]});
    field_errors(&c.json("POST", &add, Some(1), &body(0, &mine[0])).await, &not_positive);
    field_errors(&c.json("POST", &add, Some(1), &json!({"x": 1})).await, &json!({"x": ["Unknown field."]}));
    let res =
        c.json("POST", &add, Some(1), &json!({"page_number": 1, "image_key": mine[0], "chapter": elsewhere})).await;
    assert_eq!(res.general(), Some("Page added successfully."));
    assert_eq!(
        (&res.ok()["chapter"], &res.ok()["image_key"]),
        (&json!(ch), &json!(url(&mine[0]))),
        "the path's chapter"
    );
    let one = res.ok()["id"].as_str().unwrap().to_owned();
    let taken = json!({"non_field_errors": ["The fields chapter, page_number must make a unique set."]});
    field_errors(&c.json("POST", &add, Some(0), &body(1, &theirs[0])).await, &taken);
    let two = c.json("POST", &add, Some(0), &body(2, &theirs[0])).await.ok()["id"].as_str().unwrap().to_owned();
    let edit = format!("chapters/pages/{one}/");
    for who in [2, 3] {
        denied(
            &c.json("PATCH", &edit, Some(who), &json!({"page_number": 3})).await,
            "You do not have permission to update this page.",
        );
        denied(&c.bare("DELETE", &edit, Some(who)).await, "You do not have permission to delete this page.");
    }
    field_errors(
        &c.json("PATCH", &edit, Some(1), &json!({"chapter": ch})).await,
        &json!({"chapter": ["This field cannot be changed."]}),
    );
    field_errors(&c.json("PATCH", &edit, Some(1), &json!({"page_number": 2})).await, &taken);
    field_errors(
        &c.json("PATCH", &edit, Some(1), &json!({"image_key": theirs[0]})).await,
        &json!({"image_key": [NOT_UPLOADED]}),
    );
    let res = c.json("PATCH", &edit, Some(0), &json!({"page_number": 3, "image_key": url(&mine[0])})).await;
    assert_eq!(res.general(), Some("Page updated successfully."));
    assert_eq!(
        (&res.ok()["page_number"], &res.ok()["image_key"]),
        (&json!(3), &json!(url(&mine[0]))),
        "the stored file again"
    );
    let res = c.json("PATCH", &edit, Some(1), &json!({"image_key": mine[1]})).await;
    assert_eq!(c.cell("chapter_page", "image_key", &one).await.as_deref(), Some(mine[1].as_str()), "{}", res.json);
    let res = c.bare("DELETE", &edit, Some(1)).await;
    assert_eq!((res.general(), &res.ok()["id"]), (Some("Page deleted successfully."), &json!(one)));
    missing(&c.json("PATCH", &edit, Some(1), &json!({"page_number": 4})).await, "Page not found.");
    let again = c.json("POST", &add, Some(1), &body(3, &mine[2])).await;
    assert_eq!(again.ok()["page_number"], 3, "W4-MUC-7");
    assert_eq!(c.cell("chapter_page", "page_number", &one).await.as_deref(), Some("4"));
    run(&c, "UPDATE chapter SET status = 'archived' WHERE id = ?", &[&ch]).await;
    c.json("POST", &add, Some(1), &body(9, &mine[2])).await.assert_bad(ARCHIVED);
    c.json("PATCH", &format!("chapters/pages/{two}/"), Some(1), &json!({"page_number": 9})).await.assert_bad(ARCHIVED);
    c.bare("DELETE", &format!("chapters/pages/{two}/"), Some(0)).await.assert_bad(ARCHIVED);
    c.finish().await;
}

#[tokio::test]
async fn reorder_moves_every_page_at_once() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let ch = c.chapter(&comic, 0, "1.00", "draft").await;
    let mut p = Vec::new();
    for n in 1..=3 {
        p.push(c.page(&ch, 0, n, "comics/chapters/a.png").await);
    }
    let gone = c.page(&ch, 0, 4, "comics/chapters/a.png").await;
    drop_page(&c, &gone).await;
    let path = format!("chapters/{ch}/pages/reorder/");
    let swap = orders(&[(&p[0], json!(3)), (&p[1], json!(2)), (&p[2], json!(1))]);
    denied(&c.json("POST", &path, Some(2), &swap).await, "You do not have permission to reorder pages.");
    c.json("POST", &path, Some(1), &json!({}))
        .await
        .assert_bad("page_orders must be a non-empty list of page ordering objects.");
    let half = json!({"page_orders": [{"id": p[0]}]});
    c.json("POST", &path, Some(1), &half)
        .await
        .assert_bad("Each page order item must be an object containing both \"id\" and \"page_number\".");
    let twice = orders(&[(&p[0], json!(1)), (&p[0], json!(2))]);
    c.json("POST", &path, Some(1), &twice).await.assert_bad("Duplicate page IDs in request.");
    let same = orders(&[(&p[0], json!(1)), (&p[1], json!(1))]);
    c.json("POST", &path, Some(1), &same).await.assert_bad("Duplicate page numbers in request.");
    for bad in [json!(0), json!(1.5), json!("2")] {
        let body = orders(&[(&p[0], bad), (&p[1], json!(2)), (&p[2], json!(3))]);
        c.json("POST", &path, Some(1), &body)
            .await
            .assert_bad("Page numbers must be positive integers starting from 1.");
    }
    let unknown = orders(&[(&p[0], json!(1)), ("nope", json!(2))]);
    missing(&c.json("POST", &path, Some(1), &unknown).await, "Page ID nope does not exist in this chapter.");
    let short = orders(&[(&p[0], json!(1)), (&p[1], json!(2))]);
    c.json("POST", &path, Some(1), &short)
        .await
        .assert_bad("All active pages in the chapter must be included in the reorder request.");
    let res = c.json("POST", &path, Some(1), &swap).await;
    assert_eq!(
        (res.general(), res.ok()),
        (Some("Pages reordered successfully."), &json!({"success": true})),
        "W4-MUC-6"
    );
    assert_eq!(numbers(&c, &p).await, ["3", "2", "1"]);
    let onto_gone = orders(&[(&p[0], json!(4)), (&p[1], json!(1)), (&p[2], json!(2))]);
    c.json("POST", &path, Some(0), &onto_gone).await.ok();
    assert_eq!(numbers(&c, &p).await, ["4", "1", "2"], "W4-MUC-7");
    assert_eq!(c.cell("chapter_page", "page_number", &gone).await.as_deref(), Some("8"), "moved above every number");
    run(&c, "UPDATE chapter SET status = 'archived' WHERE id = ?", &[&ch]).await;
    c.json("POST", &path, Some(1), &swap).await.assert_bad(ARCHIVED);
    c.finish().await;
}

#[tokio::test]
async fn register_files_pages_after_every_number() {
    let Some(c) = Cast::start(&[], ROLES).await else { return };
    let comic = crew(&c, "published").await;
    let ch = c.chapter(&comic, 0, "1.00", "draft").await;
    c.page(&ch, 0, 1, "comics/chapters/a.png").await;
    let last = c.page(&ch, 0, 2, "comics/chapters/b.png").await;
    c.bare("DELETE", &format!("chapters/pages/{last}/"), Some(1)).await.ok();
    let mine = files(&c, 1, 2).await;
    let theirs = files(&c, 0, 1).await;
    let path = format!("chapters/{ch}/pages/register/");
    let keys = |k: Value| json!({"image_keys": k});
    denied(
        &c.json("POST", &path, Some(2), &keys(json!(mine))).await,
        "You do not have permission to register pages in this chapter.",
    );
    c.json("POST", &path, Some(1), &keys(json!([])))
        .await
        .assert_bad("image_keys must be a non-empty list of string paths.");
    c.json("POST", &path, Some(1), &keys(json!([mine[0], 3]))).await.assert_bad("File key must be a string.");
    c.json("POST", &path, Some(1), &keys(json!([mine[0], theirs[0]]))).await.assert_bad(NOT_UPLOADED);
    c.json("POST", &path, Some(1), &keys(json!(["https://cdn.example/x.png"]))).await.assert_bad(A_URL);
    let many = keys(Value::Array(vec![json!(mine[0]); 201]));
    c.json("POST", &path, Some(1), &many).await.assert_bad("Register at most 200 pages at once.");
    let res = c.json("POST", &path, Some(1), &keys(json!(mine))).await;
    assert_eq!(res.general(), Some("Registered 2 pages successfully."));
    let made = res.ok().as_array().unwrap();
    let numbers: Vec<&Value> = made.iter().map(|p| &p["page_number"]).collect();
    assert_eq!(numbers, [&json!(3), &json!(4)], "W4-MUC-7: after the deleted page too");
    assert_eq!((&made[1]["image_key"], &made[1]["chapter"]), (&json!(url(&mine[1])), &json!(ch)));
    let listed = c.get(&format!("chapters/{ch}/pages/"), Some(1)).await;
    assert_eq!(listed.ok()["data"].as_array().unwrap().len(), 3);
    run(&c, "UPDATE chapter SET status = 'archived' WHERE id = ?", &[&ch]).await;
    c.json("POST", &path, Some(1), &keys(json!(mine))).await.assert_bad(ARCHIVED);
    c.finish().await;
}
