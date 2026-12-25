//! Project files (W4-PRJ-12): the create form with a logo, images, links
//! and skills; at most ten images of at most 5 MB; server-chosen names; old
//! files removed on replace and delete. Links are https only (W4-PRJ-13).

use std::path::Path;

use serde_json::{Value, json};

use super::{P, Part, People, mark, png, send_parts};
use crate::common::{TestApp, adding_accounts};

/// The stored name behind a `/muback-media/…` URL.
fn stored(url: &Value) -> String {
    url.as_str().unwrap().strip_prefix("/muback-media/").unwrap().to_owned()
}

fn on_disk(media: &Path, name: &str) -> bool {
    media.join(name).exists()
}

#[tokio::test]
async fn a_create_stores_its_files_under_server_names_and_an_edit_replaces_them() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "prjup", 1).await;
    let skill: (String, String, String, Option<String>) =
        sqlx::query_as("SELECT id, name, code, icon FROM skill ORDER BY id LIMIT 1").fetch_one(&t.pool).await.unwrap();
    let m = mark("up");
    let image = png();
    let links = r#"[{"label": "Code", "url": "https://github.com/a/b", "position": 2}, {"label": "Demo", "url": "https://a.dev/"}]"#;
    let skills = format!(r#"["{0}", "{0}"]"#, skill.0);
    let parts: Vec<Part> = vec![
        ("title", None, m.as_bytes()),
        ("description", None, b"What it does"),
        ("links_json", None, links.as_bytes()),
        ("skill_ids_json", None, skills.as_bytes()),
        ("logo", Some("../../evil.png"), &image),
        ("images", Some("a.png"), &image),
        ("images", Some("b.png"), &image),
    ];
    let res = send_parts(&t, "POST", &format!("{P}/"), Some(p.tok(0)), &parts).await;
    let made = res.ok()["Project"].clone();
    assert_eq!(made["title"], m.as_str());
    assert_eq!(made["status"], "published");
    let logo = stored(&made["logo"]);
    assert!(logo.starts_with("projects/logos/") && !logo.contains("evil"), "{logo}");
    assert!(on_disk(&t.media, &logo));
    let images: Vec<String> = made["images"].as_array().unwrap().iter().map(|i| stored(&i["image"])).collect();
    assert_eq!(images.len(), 2);
    assert!(images.iter().all(|i| i.starts_with("projects/images/") && on_disk(&t.media, i)));
    let shown: Vec<(&str, i64)> = made["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["label"].as_str().unwrap(), l["position"].as_i64().unwrap()))
        .collect();
    assert_eq!(shown, [("Demo", 1), ("Code", 2)], "ordered by position; a missing one is the item's index");
    assert_eq!(
        made["skills"],
        json!([{"id": skill.0, "name": skill.1, "code": skill.2, "icon": skill.3}]),
        "ids deduped"
    );
    let id = made["id"].as_str().unwrap().to_owned();
    let path = format!("{P}/{id}/");
    let res =
        send_parts(&t, "PUT", &path, Some(p.tok(0)), &[("images", Some("c.png"), &image), ("logo", None, b"")]).await;
    let edited = &res.ok()["Project"];
    assert_eq!(edited["logo"], Value::Null, "an empty logo clears it");
    assert!(!on_disk(&t.media, &logo), "the old logo is removed");
    assert!(images.iter().all(|i| !on_disk(&t.media, i)), "replaced images are removed");
    let kept = stored(&edited["images"][0]["image"]);
    assert!(on_disk(&t.media, &kept));
    let res = t.json("DELETE", &path, Some(p.tok(0)), &json!({})).await;
    assert_eq!(res.general(), Some("Project deleted successfully"));
    assert!(!on_disk(&t.media, &kept), "a delete removes the files");
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn uploads_are_capped_and_links_must_be_https() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "prjcap", 1).await;
    let m = mark("cap");
    let image = png();
    let mut parts: Vec<Part> = vec![("title", None, m.as_bytes()), ("description", None, b"d")];
    parts.extend(std::iter::repeat_n(("images", Some("x.png"), image.as_slice()), 11));
    send_parts(&t, "POST", &format!("{P}/"), Some(p.tok(0)), &parts).await.assert_bad("At most 10 images are allowed.");
    let big = vec![0u8; 5 * 1024 * 1024 + 1];
    let res = send_parts(
        &t,
        "POST",
        &format!("{P}/"),
        Some(p.tok(0)),
        &[("title", None, m.as_bytes()), ("logo", Some("l.png"), &big)],
    )
    .await;
    assert_eq!(res.json["message"]["general"][0]["logo"], json!(["Image must be under 5 MB"]), "{}", res.json);
    let text = b"not an image at all, but long enough".repeat(40);
    let res = send_parts(
        &t,
        "POST",
        &format!("{P}/"),
        Some(p.tok(0)),
        &[("title", None, m.as_bytes()), ("images", Some("t.png"), &text)],
    )
    .await;
    res.assert_bad("Unsupported image format. Allowed: gif, jpg, png, webp");
    let links = br#"[{"label": "x", "url": "javascript:alert(1)"}]"#;
    let parts: &[Part] = &[("title", None, m.as_bytes()), ("description", None, b"d"), ("links_json", None, links)];
    let res = send_parts(&t, "POST", &format!("{P}/"), Some(p.tok(0)), parts).await;
    assert_eq!(
        res.json["message"]["general"][0],
        json!({"links_json": ["Enter a full link starting with https:// (e.g. https://github.com/you/project)."]})
    );
    let res = send_parts(&t, "POST", &format!("{P}/"), Some(p.tok(0)), &[("description", None, b"d")]).await;
    assert_eq!(res.json["message"]["general"][0], json!({"title": ["This field is required."]}), "W4-PRJ-7");
    let made: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects WHERE created_by = ?")
        .bind(&p.users[0].id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(made, 0, "a refused create writes nothing");
    let left = std::fs::read_dir(t.media.join("projects/images")).map_or(0, Iterator::count);
    assert_eq!(left, 0, "a refused create keeps no file");
    p.drop(&t.pool).await;
}
