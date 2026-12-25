//! Project members: the owner adds them (the person added is told, W4-PRJ-6),
//! a member may leave, nobody else changes the team.

use platform::time::drf_datetime;
use serde_json::json;

use super::{P, People, mark, notes, project};
use crate::common::{TestApp, adding_accounts};

#[tokio::test]
async fn the_owner_adds_people_who_are_told_and_may_leave() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "prjmem", 3).await;
    let (owner, added) = (&p.users[0], &p.users[1]);
    let m = mark("mem");
    let id = project(&t.pool, owner, "published", &m).await;
    let path = format!("{P}/{id}/members/");
    t.json("POST", &path, Some(p.tok(2)), &json!({"muid": added.muid}))
        .await
        .assert_bad("only the project owner can add members");
    let res = t.json("POST", &path, Some(p.tok(0)), &json!({"muid": added.muid, "role": "Designer"})).await;
    let made = res.ok()["Member"].clone();
    let at: chrono::NaiveDateTime = sqlx::query_scalar("SELECT created_at FROM project_members WHERE id = ?")
        .bind(made["id"].as_str().unwrap())
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(
        made,
        json!({"id": made["id"], "is_linked": true, "user_id": added.id, "muid": added.muid, "full_name": "Throwaway",
               "profile_pic": null, "external_name": null, "role": "Designer", "created_at": drf_datetime(at)})
    );
    assert_eq!(
        notes(&t.pool, added).await,
        [("Added to a project".to_owned(), format!("You were added to the project \"{m}\"."), owner.id.clone())]
    );
    t.json("POST", &path, Some(p.tok(0)), &json!({"user_id": added.id})).await.assert_bad("user is already a member");
    let res = t.json("POST", &path, Some(p.tok(0)), &json!({"muid": added.muid, "external_name": "Ann"})).await;
    assert_eq!(
        res.json["message"]["general"][0],
        json!({"non_field_errors": ["only one of muid, user_id, external_name may be set"]})
    );
    let res = t.json("POST", &path, Some(p.tok(0)), &json!({"external_name": "Ann"})).await;
    let outsider = res.ok()["Member"].clone();
    assert_eq!(
        (outsider["is_linked"].clone(), outsider["full_name"].clone(), outsider["muid"].clone()),
        (json!(false), json!("Ann"), json!(null))
    );
    assert!(notes(&t.pool, owner).await.is_empty(), "nobody is told of an outsider, nor of their own act");
    let member_path = |m: &serde_json::Value| format!("{P}/{id}/members/{}/", m["id"].as_str().unwrap());
    t.json("DELETE", &member_path(&outsider), Some(p.tok(1)), &json!({}))
        .await
        .assert_bad("only the project owner can remove members");
    let res = t.json("DELETE", &member_path(&made), Some(p.tok(1)), &json!({})).await;
    assert_eq!(res.general(), Some("Member removed"), "a member may leave");
    let res = t.json("DELETE", &member_path(&outsider), Some(p.tok(0)), &json!({})).await;
    assert_eq!(res.general(), Some("Member removed"));
    t.json("DELETE", &member_path(&outsider), Some(p.tok(0)), &json!({})).await.assert_bad("member not found");
    assert_eq!(t.get(&path, Some(p.tok(0))).await.ok(), &json!({"Members": []}));
    p.drop(&t.pool).await;
}
