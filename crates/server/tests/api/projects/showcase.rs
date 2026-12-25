//! Projects (`dashboard/projects/`): who sees drafts (W4-PRJ-11), who
//! edits and deletes (W4-PRJ-10), the list filters, the status action and
//! the 405s (W4-PRJ-1).

use axum::http::StatusCode;
use chrono::NaiveDateTime;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{P, People, assert_405, audits, mark, member, project};
use crate::common::{TestApp, adding_accounts, admin, token};

/// `(created_at, updated_at)` of a project, as the API writes them.
async fn stamps(pool: &MySqlPool, id: &str) -> (String, String) {
    let (c, u): (NaiveDateTime, NaiveDateTime) =
        sqlx::query_as("SELECT created_at, updated_at FROM projects WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    (drf_datetime(c), drf_datetime(u))
}

/// The list's `(count, ids)` for this query string.
async fn listed(t: &TestApp, query: &str, tok: Option<&str>) -> (u64, Vec<String>) {
    let res = t.get(&format!("{P}/?{query}"), tok).await;
    let body = res.ok();
    let ids =
        body["data"]["Projects"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_owned()).collect();
    (body["pagination"]["count"].as_u64().unwrap(), ids)
}

#[tokio::test]
async fn drafts_are_seen_only_by_their_owner_and_members() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "prjvis", 3).await;
    let (owner, mate) = (&p.users[0], &p.users[1]);
    let m = mark("vis");
    let draft = project(&t.pool, owner, "draft", &m).await;
    let link = member(&t.pool, &draft, mate).await;
    let (created, updated) = stamps(&t.pool, &draft).await;
    let joined: NaiveDateTime = sqlx::query_scalar("SELECT created_at FROM project_members WHERE id = ?")
        .bind(&link)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let expected = json!({"Project": {
        "id": draft, "title": m, "description": "About it", "status": "draft", "logo": null, "images": [], "links": [],
        "skills": [],
        "members": [{"id": link, "is_linked": true, "user_id": mate.id, "muid": mate.muid, "full_name": "Throwaway",
                     "profile_pic": null, "external_name": null, "role": "dev", "created_at": drf_datetime(joined)}],
        "votes": [], "comments": [], "created_by": "Throwaway", "created_by_id": owner.id, "created_by_muid": owner.muid,
        "updated_by": "Throwaway", "created_at": created, "updated_at": updated}});
    for who in [0, 1] {
        assert_eq!(t.get(&format!("{P}/{draft}/"), Some(p.tok(who))).await.ok(), &expected);
    }
    t.get(&format!("{P}/{draft}/"), Some(p.tok(2))).await.assert_bad("project not found");
    assert_eq!(t.get(&format!("{P}/{draft}/members/"), Some(p.tok(2))).await.ok(), &json!({"Members": []}));
    assert_eq!(
        t.get(&format!("{P}/{draft}/members/"), Some(p.tok(1))).await.ok()["Members"],
        expected["Project"]["members"]
    );
    let mine = format!("created_by={}", owner.id);
    assert_eq!(listed(&t, &format!("{mine}&status=draft"), Some(p.tok(2))).await, (0, vec![]), "status only narrows");
    assert_eq!(listed(&t, &format!("{mine}&status=draft"), Some(p.tok(1))).await, (1, vec![draft.clone()]));
    assert_eq!(
        listed(&t, &mine, Some(p.tok(0))).await,
        (1, vec![draft.clone()]),
        "the owner's own page shows every status"
    );
    assert_eq!(listed(&t, &mine, Some(p.tok(1))).await.0, 0);
    let page = format!("muid={}", mate.muid);
    assert_eq!(listed(&t, &page, Some(p.tok(1))).await, (1, vec![draft.clone()]), "a member's page lists the project");
    assert_eq!(listed(&t, &page, Some(p.tok(2))).await.0, 0);
    let res = t.get(&format!("{P}/not-a-uuid/"), Some(p.tok(0))).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "{}", res.json);
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn the_owner_edits_and_the_owner_or_an_admin_deletes() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "prjown", 2).await;
    let m = mark("own");
    let id = project(&t.pool, &p.users[0], "published", &m).await;
    let path = format!("{P}/{id}/");
    let res = t.json("PUT", &path, Some(p.tok(1)), &json!({"title": "Taken"})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    assert_eq!(res.general(), Some("only the project owner can edit the project"));
    let res = t.json("PUT", &path, Some(p.tok(0)), &json!({"title": format!("{m}2"), "status": "archived"})).await;
    let shown = &res.ok()["Project"];
    assert_eq!((shown["title"].as_str(), shown["status"].as_str()), (Some(format!("{m}2").as_str()), Some("archived")));
    let res = t.json("PUT", &path, Some(p.tok(0)), &json!({"title": "x".repeat(51), "owner": 1})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["message"]["general"][0], json!({"owner": ["Unknown field."]}));
    t.json("DELETE", &path, Some(p.tok(1)), &json!({})).await.assert_bad("Project not found");
    sqlx::query("UPDATE projects SET status = 'published' WHERE id = ?").bind(&id).execute(&t.pool).await.unwrap();
    let res = t.json("DELETE", &path, Some(p.tok(1)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    assert_eq!(res.general(), Some("only the project owner or an admin can delete the project"));
    let staff = admin(&t.pool).await;
    let res = t.json("DELETE", &path, Some(&token(&staff)), &json!({})).await;
    assert_eq!(res.ok(), &json!({}));
    assert_eq!(res.general(), Some("Project deleted successfully"));
    let logged = audits(&t.pool, "projects", &id).await;
    assert_eq!(
        logged,
        [(
            "PROJECT_DELETE".to_owned(),
            staff.id.clone(),
            json!({"title": format!("{m}2"), "status": "published", "created_by": p.users[0].id}),
            Value::Null
        )]
    );
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM projects WHERE id = ?").bind(&id).fetch_one(&t.pool).await.unwrap();
    assert_eq!(left, 0);
    sqlx::query("DELETE FROM system_action_log WHERE entity_id = ?").bind(&id).execute(&t.pool).await.unwrap();
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn the_status_action_is_the_owners() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "prjst", 2).await;
    let id = project(&t.pool, &p.users[0], "published", &mark("st")).await;
    let path = format!("{P}/{id}/status/");
    t.json("PATCH", &path, Some(p.tok(1)), &json!({"status": "draft"}))
        .await
        .assert_bad("only owner can change status");
    t.json("PATCH", &path, Some(p.tok(0)), &json!({"status": "Draft"})).await.assert_bad("invalid status");
    let res = t.json("PATCH", &path, Some(p.tok(0)), &json!({"status": "draft"})).await;
    assert_eq!(res.ok()["Project"]["status"], "draft");
    t.json("PATCH", &path, Some(p.tok(1)), &json!({"status": "published"})).await.assert_bad("project not found");
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn combinations_django_could_not_serve_are_405() {
    let Some(t) = TestApp::start().await else { return };
    let staff = admin(&t.pool).await;
    let id = uuid::Uuid::new_v4();
    let combos = [
        ("DELETE", format!("{P}/{id}/members/")),
        ("GET", format!("{P}/{id}/members/{id}/")),
        ("POST", format!("{P}/{id}/members/{id}/")),
        ("DELETE", format!("{P}/vote/")),
        ("POST", format!("{P}/vote/{id}/")),
        ("PUT", format!("{P}/comment/")),
        ("DELETE", format!("{P}/comment/")),
        ("POST", format!("{P}/comment/{id}/")),
    ];
    assert_405(&t, Some(&token(&staff)), &combos).await;
}
