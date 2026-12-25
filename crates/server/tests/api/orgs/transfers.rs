//! Transfers (`transfer/`): a merge by code, for Admins and holders of the
//! Manage Organization capability, with Django's body and messages.

use axum::http::StatusCode;
use serde_json::json;
use sqlx::MySqlPool;

use super::merges::{clean, college, discord, exists, ids_in};
use super::{ORG, audits, drop_marked, mark, member, org};
use crate::common::{Fixture, TestApp, adding_accounts, admin, drop_account, someone, throwaway, token};

/// Grants `user` the Manage Organization capability; the grant's id.
async fn capability(pool: &MySqlPool, user: &Fixture, by: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO dynamic_user (id, type, user_id, updated_by, updated_at, created_by, created_at)
         VALUES (?, 'Manage Organization', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn a_transfer_is_a_merge_by_code_for_capability_holders() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let by = admin(&t.pool).await;
    let m = mark();
    let holder = throwaway(&t.pool, "w4cap").await;
    let grant = capability(&t.pool, &holder, &by).await;
    let member_of = throwaway(&t.pool, "w4cap").await;
    let (dest, dest_code) = org(&t.pool, &format!("{m} dest"), "Community", None, &by).await;
    let (source, source_code) = org(&t.pool, &format!("{m} club"), "community", None, &by).await;
    let link = member(&t.pool, &member_of, &source, None, 2).await;
    let source_discord = discord(&t.pool, &source, &by).await;
    let tok = token(&holder);

    let res = t.json("PATCH", &format!("{ORG}/merge_organizations/{dest}/"), Some(&tok), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "the capability is no Admin role");
    let body = json!({"from_id": source_code.to_uppercase(), "to_id": dest_code});
    let res = t.json("POST", &format!("{ORG}/transfer/"), Some(&tok), &body).await;
    assert_eq!(res.ok(), &json!(["Organisations transferred successfully"]));
    assert_eq!(res.json["message"], json!({"general": []}));
    assert!(!exists(&t.pool, &source).await);
    assert_eq!(ids_in(&t.pool, "user_organization_link", &dest).await, [link], "memberships move (W3-ORG-7)");
    assert_eq!(ids_in(&t.pool, "org_discord_link", &dest).await, [source_discord], "and the rest with them");
    let audit = audits(&t.pool, "organization", &source).await;
    assert_eq!(audit.len(), 1);
    assert_eq!((audit[0].0.as_str(), audit[0].1.as_str()), ("ORG_TRANSFER", holder.id.as_str()));
    assert_eq!(audit[0].4["into"], json!(dest));
    t.upstream.wait_for_hook(&format!("community<|=|>delete<|=|>{m} club")).await;

    sqlx::query("DELETE FROM dynamic_user WHERE id = ?").bind(&grant).execute(&t.pool).await.unwrap();
    clean(&t.pool, &[&dest, &source]).await;
    drop_marked(&t.pool, &m, &[&source]).await;
    drop_account(&t.pool, &holder).await;
    drop_account(&t.pool, &member_of).await;
}

#[tokio::test]
async fn transfers_refuse_unknown_and_identical_codes_and_strangers() {
    let Some(t) = TestApp::start().await else { return };
    let by = admin(&t.pool).await;
    let tok = token(&by);
    let m = mark();
    let (dest, dest_code) = org(&t.pool, &format!("{m} dest"), "College", None, &by).await;
    let kept = college(&t.pool, &dest, &by).await;
    let (other, other_code) = org(&t.pool, &format!("{m} school"), "School", None, &by).await;
    let path = format!("{ORG}/transfer/");
    for (body, want) in [
        (json!({}), "From Organisations not present"),
        (json!({"from_id": null, "to_id": dest_code}), "From Organisations not present"),
        (json!({"from_id": "nope-code", "to_id": dest_code}), "From Organisations not present"),
        (json!({"from_id": dest_code}), "To Organisations not present"),
        (json!({"from_id": dest_code, "to_id": "nope-code"}), "To Organisations not present"),
        (
            json!({"from_id": dest_code, "to_id": dest_code.to_uppercase()}),
            "You can't merge an organization into itself.",
        ),
        (json!({"from_id": other_code, "to_id": dest_code}), "You can't merge organizations of different types."),
    ] {
        let res = t.json("POST", &path, Some(&tok), &body).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!((&res.json["message"], res.response()), (&json!({"general": []}), &json!([want])), "{body}");
    }
    let res = t.json("POST", &path, Some(&token(&someone(&t.pool).await)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(res.general(), Some("You do not have permission to access this resource."));
    let res = t.json("POST", &path, None, &json!({})).await;
    assert!(matches!(res.status.as_u16(), 401 | 403) && res.json["hasError"] == true, "{}", res.json);
    let res = t.json("GET", &path, Some(&tok), &json!({})).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(exists(&t.pool, &dest).await, "one organisation named twice is never deleted (W3-ORG-23)");
    assert!(exists(&t.pool, &other).await, "nor one of another type (W4-ORG-8)");
    assert_eq!(ids_in(&t.pool, "college", &dest).await, [kept]);
    assert_eq!(audits(&t.pool, "organization", &dest).await.len(), 0);
    clean(&t.pool, &[&dest, &other]).await;
    drop_marked(&t.pool, &m, &[]).await;
}
