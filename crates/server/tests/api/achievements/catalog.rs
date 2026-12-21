//! The catalog: `list/`, `create/`, `update/{id}/`, `delete/{id}/`.

use axum::body::Body;
use axum::http::{StatusCode, header};
use serde_json::{Value, json};

use super::{ACH, Ach, MARK, listed};
use crate::common::{multipart, request};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// One stored icon file per achievement row that names one.
fn icon_files(t: &Ach) -> usize {
    std::fs::read_dir(t.t.media.join("achievements/icons")).map_or(0, Iterator::count)
}

#[tokio::test]
async fn managers_create_achievements_with_checked_fields() {
    let Some(t) = Ach::start().await else { return };
    let body = |name: &str| json!({"name": format!("{MARK}{name}"), "description": "Kept now", "tags": ["a"], "type": "badge", "has_vc": "yes"});
    let res = t.as_(&t.plain_token, "POST", "create/", &body("plain")).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    let res = t.holder("POST", "create/", &body("one")).await;
    assert_eq!(res.general(), Some(&*format!("Achievement '{MARK}one' created successfully!")), "{}", res.json);
    let (description, has_vc, tags, icon, by): (String, bool, String, Option<String>, String) = sqlx::query_as(
        "SELECT description, has_vc, CAST(tags AS CHAR), icon, created_by FROM achievement WHERE name = ?",
    )
    .bind(format!("{MARK}one"))
    .fetch_one(&t.t.pool)
    .await
    .unwrap();
    assert_eq!((description.as_str(), has_vc, tags.as_str(), icon.as_deref()), ("Kept now", true, "[\"a\"]", Some("")));
    assert_eq!(by, t.holder.id);
    t.holder("POST", "create/", &body("one")).await.assert_bad("Name already exists");
    t.holder("POST", "create/", &json!({"name": "x", "tags": []}))
        .await
        .assert_bad("Missing required fields: description, type, has_vc");
    let mut bad = body("bad");
    bad["name"] = json!("n".repeat(76));
    bad["icon"] = json!("javascript:alert(1)");
    bad["tags"] = json!("{\"a\": 1}");
    let res = t.holder("POST", "create/", &bad).await;
    res.assert_bad("Invalid Data");
    assert_eq!(
        res.response(),
        &json!({
            "name": ["Ensure this field has no more than 75 characters."],
            "icon": ["Enter a valid URL."],
            "tags": ["Expected a list of items but got type \"dict\"."],
        })
    );
    let mut lvl = body("lvl");
    lvl["level_id"] = json!("no-such-level");
    t.holder("POST", "create/", &lvl).await.assert_bad("Invalid level_id");
    let mut linked = body("linked");
    linked["icon"] = json!("https://cdn.example/i.png");
    assert_eq!(t.holder("POST", "create/", &linked).await.status, StatusCode::OK);
    let list = t.get(&t.plain_token, "list/").await;
    assert_eq!(listed(list.ok(), "linked").unwrap()["icon_url"], "https://cdn.example/i.png");
    t.done().await;
}

async fn upload(t: &Ach, method: &str, path: &str, fields: &[(&str, &str)], icon: Option<&[u8]>) -> crate::common::Res {
    let boundary = "mulearn-rs-boundary";
    let mut body = Vec::new();
    for (k, v) in fields {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").bytes());
    }
    if let Some(bytes) = icon {
        let (_, part) = multipart("icon", Some("i.png"), "image/png", bytes);
        body.extend(part);
    } else {
        body.extend(format!("--{boundary}--\r\n").bytes());
    }
    let req = request(method, &format!("{ACH}/{path}"), Some(&t.holder_token))
        .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap();
    t.t.call(req).await
}

#[tokio::test]
async fn icon_files_must_be_raster_and_are_stored_only_for_accepted_writes() {
    let Some(t) = Ach::start().await else { return };
    let name = format!("{MARK}file");
    let fields =
        [("name", name.as_str()), ("description", "d"), ("tags", "[\"x\",\"y\"]"), ("type", "badge"), ("has_vc", "0")];
    upload(&t, "POST", "create/", &fields, Some(b"<svg onload=alert(1)>"))
        .await
        .assert_bad("Invalid file type. Allowed: jpg, jpeg, png, gif, webp");
    assert_eq!(icon_files(&t), 0);
    let res = upload(&t, "POST", "create/", &fields, Some(PNG)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    let (id, icon, tags): (String, String, String) =
        sqlx::query_as("SELECT id, icon, CAST(tags AS CHAR) FROM achievement WHERE name = ?")
            .bind(&name)
            .fetch_one(&t.t.pool)
            .await
            .unwrap();
    let file = icon.strip_prefix("achievements/icons/").and_then(|f| f.strip_suffix(".png"));
    assert!(file.is_some_and(|f| uuid::Uuid::parse_str(f).is_ok()), "a new file name: {icon}");
    assert_eq!(std::fs::read(t.t.media.join(&icon)).unwrap(), PNG);
    assert_eq!(tags, "[\"x\", \"y\"]", "a form's tags are read once (W2-IGA-25)");
    let list = t.get(&t.plain_token, "list/").await;
    assert_eq!(listed(list.ok(), "file").unwrap()["icon_url"], json!(format!("http://media.test/muback-media/{icon}")));
    let res = upload(&t, "PUT", &format!("update/{id}/"), &[("name", &format!("{MARK}taken"))], Some(PNG)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
    let renamed: String =
        sqlx::query_scalar("SELECT icon FROM achievement WHERE id = ?").bind(&id).fetch_one(&t.t.pool).await.unwrap();
    assert_ne!(renamed, icon);
    assert_eq!(icon_files(&t), 2);
    t.achievement("other", false).await;
    let res = upload(&t, "PUT", &format!("update/{id}/"), &[("name", &format!("{MARK}other"))], Some(PNG)).await;
    res.assert_bad("Invalid Data");
    assert_eq!(icon_files(&t), 2, "a refused update stores no file");
    t.done().await;
}

#[tokio::test]
async fn a_name_taken_after_the_icon_is_stored_leaves_no_file() {
    let Some(t) = Ach::start().await else { return };
    let name = format!("{MARK}race");
    let before = icon_files(&t);
    // Another writer's row, not yet committed: the name check misses it, the unique key does not.
    let mut other = t.t.pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO achievement (id, name, description, icon, has_vc, tags, type, updated_by, updated_at, created_by,
                                  created_at)
         VALUES (UUID(), ?, '', '', 0, '[]', 'badge', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&name)
    .bind(&t.admin.id)
    .bind(&t.admin.id)
    .execute(&mut *other)
    .await
    .unwrap();
    let fields = [("name", name.as_str()), ("description", "d"), ("tags", "[]"), ("type", "badge"), ("has_vc", "0")];
    let me = &t;
    let commit_once_stored = async move {
        let start = std::time::Instant::now();
        while icon_files(me) == before {
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "the icon was never stored");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        other.commit().await.unwrap();
    };
    let (res, ()) = tokio::join!(upload(&t, "POST", "create/", &fields, Some(PNG)), commit_once_stored);
    res.assert_bad("Name already exists");
    assert_eq!(icon_files(&t), before, "the stored icon is removed");
    t.done().await;
}

#[tokio::test]
async fn edits_write_only_the_fields_sent() {
    let Some(t) = Ach::start().await else { return };
    let id = t.achievement("edit", false).await;
    t.achievement("taken", false).await;
    let path = format!("update/{id}/");
    let res = t.holder("PUT", &path, &json!({"description": "new", "is_active": false, "icon": ""})).await;
    assert_eq!(res.general(), Some("Achievement updated successfully"), "{}", res.json);
    let row: (String, String, String, Option<String>, String) =
        sqlx::query_as("SELECT name, description, type, icon, updated_by FROM achievement WHERE id = ?")
            .bind(&id)
            .fetch_one(&t.t.pool)
            .await
            .unwrap();
    assert_eq!(row, (format!("{MARK}edit"), "new".into(), "badge".into(), Some(String::new()), t.holder.id.clone()));
    let res = t.holder("PUT", &path, &json!({"id": "x", "created_by": "y", "category": "z"})).await;
    res.assert_bad("Invalid Data");
    let unknown = json!({"id": ["Unknown field."], "created_by": ["Unknown field."], "category": ["Unknown field."]});
    assert_eq!(res.response(), &unknown);
    let res = t.holder("PUT", &path, &json!({"name": format!("{MARK}TAKEN")})).await;
    res.assert_bad("Invalid Data");
    assert_eq!(res.response(), &json!({"name": ["achievement with this name already exists."]}));
    t.holder("PUT", "update/no-such-id/", &json!({})).await.assert_bad("Achievement not found");
    t.holder("PUT", &path, &json!({"level_id": "nope"})).await.assert_bad("Invalid level_id");
    t.done().await;
}

#[tokio::test]
async fn the_list_reads_as_django_and_marks_holdings() {
    let Some(t) = Ach::start().await else { return };
    let id = t.achievement("listed", true).await;
    t.hold(&t.plain, &id, "").await;
    let anon = t.t.get(&format!("{ACH}/list/"), None).await;
    assert_eq!((anon.status, &anon.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)), "{}", anon.json);
    let res = t.get(&t.holder_token, &format!("list/?user_id={}", t.plain.id)).await;
    let row = listed(res.ok(), "listed").unwrap();
    let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "icon_url",
            "has_achievement",
            "name",
            "description",
            "icon",
            "has_vc",
            "tags",
            "type",
            "template_id",
            "updated_at",
            "created_at",
            "level_id",
            "updated_by",
            "created_by"
        ]
    );
    assert_eq!((row["has_achievement"].clone(), row["icon_url"].clone()), (json!(true), Value::Null));
    assert!(row["created_at"].as_str().unwrap().ends_with('Z'));
    let res = t.get(&t.holder_token, "list/").await;
    assert_eq!(listed(res.ok(), "listed").unwrap()["has_achievement"], false);
    t.done().await;
}

#[tokio::test]
async fn held_achievements_are_not_deleted() {
    let Some(t) = Ach::start().await else { return };
    let held = t.achievement("held", false).await;
    t.hold(&t.plain, &held, "").await;
    let free = t.achievement("free", false).await;
    t.rule(&free, 1, "milestone", &json!({"milestone_type": "total_karma", "required_value": 1}), true).await;
    let res = t.as_(&t.plain_token, "DELETE", &format!("delete/{free}/"), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    t.holder("DELETE", &format!("delete/{held}/"), &json!({}))
        .await
        .assert_bad("This achievement is in use (holders: 1) and cannot be deleted.");
    assert_eq!(t.holdings(&t.plain, &held).await, 1);
    let res = t.holder("DELETE", &format!("delete/{free}/"), &json!({})).await;
    assert_eq!(res.general(), Some("Achievement deleted successfully"), "{}", res.json);
    let rules: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM achievement_rule WHERE achievement_id = ?")
        .bind(&free)
        .fetch_one(&t.t.pool)
        .await
        .unwrap();
    assert_eq!(rules, 0);
    t.holder("DELETE", &format!("delete/{free}/"), &json!({})).await.assert_bad("Achievement not found");
    t.done().await;
}
