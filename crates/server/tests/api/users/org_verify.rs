//! `unverified-org-links/`: the pending membership queue.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{U, bare, lock, strip};
use crate::common::{Fixture, TestApp, admin, grant, token};

async fn college(pool: &MySqlPool, offset: u32) -> String {
    let sql = format!("SELECT id FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 1 OFFSET {offset}");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap()
}

/// Links `user` to `org`; the link's id.
async fn link(pool: &MySqlPool, user: &Fixture, org: &str, verified: bool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(org)
    .bind(verified)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn verified(pool: &MySqlPool, link: &str) -> bool {
    sqlx::query_scalar("SELECT verified FROM user_organization_link WHERE id = ?")
        .bind(link)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `(actor, subject, old, new)` of the audit rows about `link`, oldest first.
async fn audits(pool: &MySqlPool, link: &str) -> Vec<(String, String, String, String)> {
    sqlx::query_as(
        "SELECT actor_user_id, subject_user_id, CAST(old_data AS CHAR), CAST(new_data AS CHAR) FROM system_action_log
          WHERE action_type = 'ORG_LINK_VERIFY' AND entity_id = ? ORDER BY created_at, id",
    )
    .bind(link)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn ids(page: &Value) -> Vec<&str> {
    page["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn campus_leads_verify_their_own_colleges_pending_links() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let (lead, member, outsider, homeless) =
        (bare(&t.pool, 7).await, bare(&t.pool, 8).await, bare(&t.pool, 9).await, bare(&t.pool, 10).await);
    let (a, b) = (college(&t.pool, 0).await, college(&t.pool, 1).await);
    link(&t.pool, &lead, &a, true).await;
    grant(&t.pool, &lead, "Campus Lead", true, true).await;
    let pending = link(&t.pool, &member, &a, false).await;
    let elsewhere = link(&t.pool, &outsider, &b, false).await;
    link(&t.pool, &homeless, &a, false).await;
    grant(&t.pool, &homeless, "Campus Lead", true, true).await;
    let (lead_tok, admin) = (token(&lead), admin(&t.pool).await);
    let admin_tok = token(&admin);
    let path = |id: &str| format!("{U}/unverified-org-links/{id}/");

    let res = t.get(&format!("{U}/unverified-org-links/?sortBy=-created_at&perPage=1000"), Some(&lead_tok)).await;
    let page = res.ok();
    assert!(ids(page).contains(&pending.as_str()) && !ids(page).contains(&elsewhere.as_str()), "{page}");
    let row = page["data"].as_array().unwrap().iter().find(|r| r["id"] == json!(pending)).unwrap();
    let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "user_id",
            "full_name",
            "muid",
            "email",
            "mobile",
            "joined",
            "org_id",
            "org_title",
            "org_type",
            "graduation_year",
            "is_alumni",
            "link_created_at"
        ]
    );
    assert_eq!((&row["user_id"], &row["org_id"], &row["org_type"]), (&json!(member.id), &json!(a), &json!("College")));
    assert!(row["link_created_at"].as_str().unwrap().ends_with('Z'));
    let res = t.get(&format!("{U}/unverified-org-links/?sortBy=-created_at&perPage=1000"), Some(&admin_tok)).await;
    assert!(ids(res.ok()).contains(&elsewhere.as_str()), "an Admin sees every college");
    let email: String = sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?")
        .bind(&outsider.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let search: String = form_urlencoded::byte_serialize(email.as_bytes()).collect();
    let res = t.get(&format!("{U}/unverified-org-links/?search={search}&perPage=1000"), Some(&admin_tok)).await;
    let found = res.ok();
    assert!(ids(found).contains(&elsewhere.as_str()), "a search finds the member: {found}");
    let shown = found["data"].as_array().unwrap().len();
    assert_eq!(found["pagination"]["count"], json!(shown), "the searched count reads the same joins as the rows");
    let res = t.get(&format!("{U}/unverified-org-links/"), Some(&token(&homeless))).await;
    res.assert_bad("You do not have a verified campus organization.");

    let res = t.json("PATCH", &path(&elsewhere), Some(&lead_tok), &json!({"verified": true})).await;
    res.assert_bad("You can only manage links for your own campus.");
    let res = t.json("PATCH", &path(&pending), Some(&lead_tok), &json!({"verified": "yes"})).await;
    res.assert_bad("Please provide a valid boolean 'verified' value in the request body.");
    let res = t.json("PATCH", &path(&pending), Some(&lead_tok), &json!({"verified": true})).await;
    assert_eq!(res.general(), Some("Verification status set to True."), "{}", res.json);
    assert_eq!(res.response()["id"], json!(pending));
    assert!(verified(&t.pool, &pending).await);
    let lead_row =
        (lead.id.clone(), member.id.clone(), r#"{"verified": false}"#.to_owned(), r#"{"verified": true}"#.to_owned());
    assert_eq!(audits(&t.pool, &pending).await, std::slice::from_ref(&lead_row));
    let res = t.json("PATCH", &path(&pending), Some(&lead_tok), &json!({"verified": false})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some("Only an Admin can remove a verification.")));
    assert!(verified(&t.pool, &pending).await);
    let res = t.json("PATCH", &path(&pending), Some(&admin_tok), &json!({"verified": false})).await;
    assert_eq!(res.general(), Some("Verification status set to False."), "{}", res.json);
    assert!(!verified(&t.pool, &pending).await);
    let res = t.json("PATCH", &path(&pending), Some(&admin_tok), &json!({"verified": false})).await;
    assert_eq!(res.status, StatusCode::OK);
    let admin_row =
        (admin.id.clone(), member.id.clone(), r#"{"verified": true}"#.to_owned(), r#"{"verified": false}"#.to_owned());
    // Both rows can fall in one second (the column keeps no fraction): compare them unordered.
    let (mut logged, mut want) = (audits(&t.pool, &pending).await, vec![lead_row, admin_row]);
    logged.sort();
    want.sort();
    assert_eq!(logged, want, "an unchanged link logs nothing");

    t.json("PATCH", &path("no-such-link"), Some(&admin_tok), &json!({"verified": true}))
        .await
        .assert_bad("Organization link not found.");
    let res = t.get(&format!("{U}/unverified-org-links/"), Some(&token(&member))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(t.get(&path(&pending), Some(&admin_tok)).await.status, StatusCode::METHOD_NOT_ALLOWED);
    let res = t.json("PATCH", &format!("{U}/unverified-org-links/"), Some(&admin_tok), &json!({})).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);

    sqlx::query("DELETE FROM system_action_log WHERE action_type = 'ORG_LINK_VERIFY' AND entity_id = ?")
        .bind(&pending)
        .execute(&t.pool)
        .await
        .unwrap();
    for user in [&lead, &member, &outsider, &homeless] {
        strip(&t.pool, user).await;
    }
}

#[tokio::test]
async fn suspended_accounts_leave_the_queue() {
    // It suspends a seeded account: counts of every account wait for it.
    let _accounts = crate::common::adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let gone = bare(&t.pool, 11).await;
    let a = college(&t.pool, 0).await;
    let pending = link(&t.pool, &gone, &a, false).await;
    let admin_tok = token(&admin(&t.pool).await);
    let listed = || async {
        let res = t.get(&format!("{U}/unverified-org-links/?sortBy=-created_at&perPage=1000"), Some(&admin_tok)).await;
        ids(res.ok()).contains(&pending.as_str())
    };
    assert!(listed().await);
    sqlx::query("UPDATE `user` SET suspended_at = UTC_TIMESTAMP(), suspended_by = id WHERE id = ?")
        .bind(&gone.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let hidden = !listed().await;
    let path = format!("{U}/unverified-org-links/{pending}/");
    let set = t.json("PATCH", &path, Some(&admin_tok), &json!({"verified": true})).await;
    let kept = !verified(&t.pool, &pending).await;
    sqlx::query("UPDATE `user` SET suspended_at = NULL, suspended_by = NULL WHERE id = ?")
        .bind(&gone.id)
        .execute(&t.pool)
        .await
        .unwrap();
    strip(&t.pool, &gone).await;
    assert!(hidden, "ADR 0012: a deleted account is not in the queue");
    set.assert_bad(users::org_verify::NOT_FOUND);
    assert!(kept, "nor is its link verified");
}

#[tokio::test]
async fn a_verification_locks_the_user_before_the_link() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let member = bare(&t.pool, 24).await;
    let pending = link(&t.pool, &member, &college(&t.pool, 0).await, false).await;
    let admin_tok = token(&admin(&t.pool).await);
    let mut held = t.pool.begin().await.unwrap();
    assert!(platform::db::lock_user(&mut held, &member.id).await.unwrap().is_active());
    let path = format!("{U}/unverified-org-links/{pending}/");
    let patch = t.spawn_json("PATCH", &path, Some(&admin_tok), &json!({"verified": true}));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let free = sqlx::query("SELECT id FROM user_organization_link WHERE id = ? FOR UPDATE NOWAIT")
        .bind(&pending)
        .fetch_optional(&mut *held)
        .await;
    held.rollback().await.unwrap();
    let res = patch.await.unwrap();
    let done = verified(&t.pool, &pending).await;
    strip(&t.pool, &member).await;
    sqlx::query("DELETE FROM system_action_log WHERE action_type = 'ORG_LINK_VERIFY' AND entity_id = ?")
        .bind(&pending)
        .execute(&t.pool)
        .await
        .unwrap();
    assert!(free.is_ok(), "the link stays free while the user's row is held: {free:?}");
    res.ok();
    assert!(done);
}
