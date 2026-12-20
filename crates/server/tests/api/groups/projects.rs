//! Impact projects: the public list, a group's list, create, edit, delete
//! and the image.

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{IG, LONE, drop_igs, insert_ig, serial};
use crate::common::{Fixture, PNG, TestApp, admin, grant, multipart, pick, request, token};

const MARK: &str = "W2G pj ";
const CODE: &str = "WWP";

async fn tidy(pool: &MySqlPool, users: &[&Fixture]) {
    sqlx::query(
        "DELETE b FROM broadcast_notification b JOIN interest_group g ON g.id = b.target_id
         WHERE b.target_type = 'interest_group' AND g.name LIKE CONCAT(?, '%')",
    )
    .bind(MARK)
    .execute(pool)
    .await
    .unwrap();
    drop_igs(pool, MARK).await;
    for user in users {
        sqlx::query(
            "DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id
             WHERE l.user_id = ? AND l.created_by = l.user_id AND r.title = BINARY ?",
        )
        .bind(&user.id)
        .bind(format!("{CODE} IGLead"))
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query("DELETE FROM role WHERE title = BINARY ?").bind(format!("{CODE} IGLead")).execute(pool).await.unwrap();
}

fn of(ig: &str) -> String {
    format!("{IG}/{ig}/impact-projects/")
}

#[tokio::test]
async fn a_groups_managers_write_its_impact_projects() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let admin = admin(pool).await;
    let (lead, member, learner) = (pick(pool, LONE, 0).await, pick(pool, LONE, 1).await, pick(pool, LONE, 2).await);
    tidy(pool, &[&lead]).await;
    let ig = insert_ig(pool, &format!("{MARK}one"), CODE, "active", &admin.id, &json!([])).await;
    let other = insert_ig(pool, &format!("{MARK}two"), "WWQ", "active", &admin.id, &json!([])).await;
    grant(pool, &lead, &format!("{CODE} IGLead"), true, true).await;
    let (tok, learner_tok) = (token(&lead), token(&learner));

    let res = t.json("POST", &of(&ig), Some(&learner_tok), &json!({"title": "x", "description": "y"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "refusals are 403 (W2-IGA-4)");
    assert_eq!(res.general(), Some("You do not have permission to manage this Interest Group"));
    t.json("POST", &of("w2g-none"), Some(&tok), &json!({})).await.assert_bad("Interest Group Does Not Exist");
    let res = t.json("POST", &of(&ig), Some(&tok), &json!({"title": " "})).await;
    assert_eq!(res.json["message"]["title"], json!(["This field may not be blank."]));
    assert_eq!(res.json["message"]["description"], json!(["This field is required."]));
    let unknown = json!({"title": "t", "description": "d", "team": [{"muid": "w2g-nobody@x"}],
                         "links": [{"label": "a", "url": "nope"}]});
    t.json("POST", &of(&ig), Some(&tok), &unknown).await.assert_bad("No user found with muid 'w2g-nobody@x'");

    let body = json!({"title": "Kiosk", "description": "A kiosk", "ig": "ignored", "created_by": admin.id,
        "team": [{"muid": member.muid.to_uppercase(), "is_lead": true}, {"muid": member.muid}],
        "links": [{"label": "Repo", "url": "https://github.com/x"}]});
    let made = t.json("POST", &of(&ig), Some(&tok), &body).await;
    let project = made.ok()["impactProject"].clone();
    let id = project["id"].as_str().unwrap().to_owned();
    assert_eq!((project["ig_id"].as_str(), project["title"].as_str()), (Some(ig.as_str()), Some("Kiosk")));
    let team = project["team"].as_array().unwrap();
    assert_eq!(team.len(), 1, "two spellings of one μID are one member (W2-IGA-59)");
    assert_eq!((&team[0]["muid"], &team[0]["is_lead"]), (&json!(member.muid), &json!(true)));
    assert_eq!(project["links"], json!([{"label": "Repo", "url": "https://github.com/x"}]));
    assert_eq!(project["image"], Value::Null);
    let by: String = sqlx::query_scalar("SELECT created_by FROM impact_project WHERE id = ?")
        .bind(&id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(by, lead.id, "the server sets the creator");
    let note: (String, String) = sqlx::query_as(
        "SELECT title, description FROM broadcast_notification WHERE target_type = 'interest_group' AND target_id = ?",
    )
    .bind(&ig)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(note, ("New Impact Project Published".into(), format!("\"Kiosk\" has been published in {MARK}one.")));

    let listed = t.get(&format!("{}?search=kios", of(&ig)), Some(&learner_tok)).await;
    assert_eq!(listed.ok()["data"][0]["id"], json!(id));
    let public = format!("{IG}/impact-projects/public/?ig_id={ig}");
    assert_eq!(t.get(&public, None).await.ok()["pagination"]["count"], json!(1));
    sqlx::query("UPDATE interest_group SET status = 'inactive' WHERE id = ?").bind(&ig).execute(pool).await.unwrap();
    assert_eq!(t.get(&public, None).await.ok()["pagination"]["count"], json!(0), "hidden group (W2-IGA-58)");
    t.get(&of(&ig), Some(&learner_tok)).await.assert_bad("Interest Group Does Not Exist");
    assert_eq!(t.get(&of(&ig), Some(&tok)).await.ok()["pagination"]["count"], json!(1), "its managers see it");

    let one = format!("{}{id}/", of(&ig));
    let res = t.json("PATCH", &one, Some(&tok), &json!({"title": "Kiosk 2"})).await;
    let edited = res.ok()["impactProject"].clone();
    assert_eq!((edited["title"].as_str(), edited["team"].as_array().map(Vec::len)), (Some("Kiosk 2"), Some(1)));
    let res = t.json("PATCH", &one, Some(&tok), &json!({"team": [], "links": []})).await;
    let cleared = res.ok()["impactProject"].clone();
    assert_eq!((&cleared["team"], &cleared["links"], &cleared["title"]), (&json!([]), &json!([]), &json!("Kiosk 2")));
    t.json("PATCH", &format!("{}w2g-none/", of(&ig)), Some(&tok), &json!({}))
        .await
        .assert_bad("Impact Project Does Not Exist");
    let elsewhere = format!("{}{id}/", of(&other));
    t.json("PATCH", &elsewhere, Some(&token(&admin)), &json!({"title": "moved"}))
        .await
        .assert_bad("Impact Project Does Not Exist");
    let res = t.json("PATCH", &one, Some(&tok), &json!({"id": "x"})).await;
    assert_eq!(res.json["message"]["id"], json!(["Unknown field."]));

    let image = format!("{one}image/");
    let send = |ct: String, body: Vec<u8>| {
        request("POST", &image, Some(&tok)).header("content-type", ct).body(Body::from(body)).unwrap()
    };
    t.json("POST", &image, Some(&tok), &json!({})).await.assert_bad("No image provided");
    let (ct, body) = multipart("image", Some("a.svg"), "image/svg+xml", b"<svg onload=x/>");
    t.call(send(ct, body)).await.assert_bad("Expected an image file");
    let (ct, body) = multipart("image", Some("a.png"), "image/png", PNG);
    let url = format!("http://media.test/muback-media/impact_project/image/{id}.png");
    assert_eq!(t.call(send(ct, body)).await.ok()["image"], json!(url));
    let file = t.media.join(format!("impact_project/image/{id}.png"));
    assert_eq!(std::fs::read(&file).unwrap(), PNG);
    assert_eq!(t.get(&of(&ig), Some(&tok)).await.ok()["data"][0]["image"], json!(url));

    let res = t.call(request("DELETE", &one, Some(&learner_tok)).body(Body::empty()).unwrap()).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = t.call(request("DELETE", &one, Some(&tok)).body(Body::empty()).unwrap()).await;
    assert_eq!(res.general(), Some("Impact Project deleted successfully"));
    assert!(!file.exists(), "the image goes with the project");
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM impact_project WHERE id = ?").bind(&id).fetch_one(pool).await.unwrap();
    assert_eq!(left, 0);
    t.call(request("DELETE", &one, Some(&tok)).body(Body::empty()).unwrap())
        .await
        .assert_bad("Impact Project Does Not Exist");
    tidy(pool, &[&lead]).await;
}
