//! Issuing by hand: `manual-issue/`, `revoke/`, `audit/{muid}/` and
//! `issued-log/`.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{Ach, MARK};

const NOT_SELF: &str = "You cannot issue or revoke your own achievements";

#[tokio::test]
async fn admins_issue_plain_achievements_and_grant_vc_ones() {
    let Some(t) = Ach::start().await else { return };
    let plain = t.achievement("hand", false).await;
    let vc = t.achievement("vc", true).await;
    let body = |a: &str| json!({"muid": t.plain.muid, "achievement_id": a});
    let res = t.as_(&t.plain_token, "POST", "manual-issue/", &body(&plain)).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = t.holder("POST", "manual-issue/", &body(&plain)).await;
    assert_eq!(res.general(), Some(&*format!("Achievement '{MARK}hand' issued to user")), "{}", res.json);
    t.holder("POST", "manual-issue/", &body(&plain)).await.assert_bad("Achievement already issued or failed");
    assert_eq!(t.audits(&t.plain, &plain).await, [("issued".to_owned(), Some(0), json!({"source": "admin_manual"}))]);
    let (by, version): (String, i32) = sqlx::query_as(
        "SELECT created_by, rule_version FROM user_achievements_log WHERE user_id = ? AND achievement_id = ?",
    )
    .bind(&t.plain.id)
    .bind(&plain)
    .fetch_one(&t.t.pool)
    .await
    .unwrap();
    assert_eq!((by, version), (t.holder.id.clone(), 0));
    let res = t.holder("POST", "manual-issue/", &body(&vc)).await;
    assert_eq!(res.general(), Some(&*format!("Eligibility granted for '{MARK}vc'")), "{}", res.json);
    assert_eq!(t.holdings(&t.plain, &vc).await, 0, "a VC achievement is claimed by its holder (Q10)");
    t.holder("POST", "manual-issue/", &body(&vc)).await.assert_bad("Already eligible");
    t.hold(&t.plain, &vc, "").await;
    sqlx::query("UPDATE achievement_eligibility_grant SET status = 'revoked' WHERE user_id = ? AND achievement_id = ?")
        .bind(&t.plain.id)
        .bind(&vc)
        .execute(&t.t.pool)
        .await
        .unwrap();
    t.holder("POST", "manual-issue/", &body(&vc)).await.assert_bad("Achievement already issued");
    t.holder("POST", "manual-issue/", &json!({"muid": t.plain.muid}))
        .await
        .assert_bad("muid and achievement_id are required");
    t.holder("POST", "manual-issue/", &json!({"muid": "", "achievement_id": plain}))
        .await
        .assert_bad("muid and achievement_id are required");
    t.holder("POST", "manual-issue/", &json!({"muid": "no-such-muid", "achievement_id": plain}))
        .await
        .assert_bad("User not found");
    t.holder("POST", "manual-issue/", &json!({"muid": t.plain.muid, "achievement_id": "nope"}))
        .await
        .assert_bad("Achievement not found");
    let res = t.holder("POST", "manual-issue/", &json!({"muid": t.holder.muid, "achievement_id": plain})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(NOT_SELF)), "{}", res.json);
    t.done().await;
}

#[tokio::test]
async fn revokes_take_the_holding_or_the_grant() {
    let Some(t) = Ach::start().await else { return };
    let held = t.achievement("revoke", true).await;
    t.hold(&t.plain, &held, "").await;
    sqlx::query(
        "INSERT INTO achievement_eligibility_grant (id, user_id, achievement_id, status, granted_by, source, created_at,
                                                   updated_at)
         VALUES (UUID(), ?, ?, 'claimed', ?, 'bulk_issue', UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&t.plain.id)
    .bind(&held)
    .bind(&t.admin.id)
    .execute(&t.t.pool)
    .await
    .unwrap();
    let body = |a: &str| json!({"muid": t.plain.muid, "achievement_id": a, "reason": "W2A test"});
    let res = t.holder("POST", "revoke/", &body(&held)).await;
    assert_eq!(res.general(), Some("Achievement revoked successfully"), "{}", res.json);
    assert_eq!(t.holdings(&t.plain, &held).await, 0);
    assert_eq!(t.grant_status(&t.plain, &held).await.as_deref(), Some("revoked"), "W2-IGA-34");
    assert_eq!(t.audits(&t.plain, &held).await, [("revoked".to_owned(), None, json!({"reason": "W2A test"}))]);
    t.holder("POST", "revoke/", &body(&held)).await.assert_bad("Achievement not found for user");
    let res = t.holder("POST", "manual-issue/", &json!({"muid": t.plain.muid, "achievement_id": held})).await;
    assert_eq!(res.status, StatusCode::OK, "a revoked grant is granted again: {}", res.json);
    let res = t.holder("POST", "revoke/", &body(&held)).await;
    assert_eq!(res.general(), Some("Eligibility grant revoked successfully"), "{}", res.json);
    assert_eq!(t.grant_status(&t.plain, &held).await.as_deref(), Some("revoked"), "a pending grant is revoked");
    let res = t.holder("POST", "revoke/", &json!({"muid": t.holder.muid, "achievement_id": held})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(NOT_SELF)));
    assert_eq!(t.as_(&t.plain_token, "POST", "revoke/", &body(&held)).await.status, StatusCode::FORBIDDEN);
    t.done().await;
}

#[tokio::test]
async fn the_logs_show_newest_first() {
    let Some(t) = Ach::start().await else { return };
    let a = t.achievement("logged", false).await;
    let res = t.holder("POST", "manual-issue/", &json!({"muid": t.plain.muid, "achievement_id": a})).await;
    assert_eq!(res.status, StatusCode::OK);
    t.holder("POST", "revoke/", &json!({"muid": t.plain.muid, "achievement_id": a})).await;
    t.holder("POST", "manual-issue/", &json!({"muid": t.plain.muid, "achievement_id": a})).await;
    let res = t.get(&t.holder_token, &format!("audit/{}/", t.plain.muid)).await;
    let rows: Vec<&Value> = res.ok().as_array().unwrap().iter().filter(|r| r["achievement_id"] == json!(a)).collect();
    assert_eq!(rows.len(), 3);
    let keys: Vec<&str> = rows[0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "achievement_id",
            "achievement_name",
            "action",
            "rule_version",
            "metadata",
            "performed_by",
            "created_at"
        ]
    );
    let mut actions: Vec<&str> = rows.iter().map(|r| r["action"].as_str().unwrap()).collect();
    actions.sort_unstable();
    assert_eq!(actions, ["issued", "issued", "revoked"], "rows in one second tie on created_at");
    sqlx::query(
        "UPDATE achievement_audit_log SET created_at = created_at - INTERVAL 1 DAY
         WHERE user_id = ? AND achievement_id = ? AND action = 'revoked'",
    )
    .bind(&t.plain.id)
    .bind(&a)
    .execute(&t.t.pool)
    .await
    .unwrap();
    let res = t.get(&t.holder_token, &format!("audit/{}/", t.plain.muid)).await;
    let order: Vec<&str> = res
        .ok()
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["achievement_id"] == json!(a))
        .map(|r| r["action"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["issued", "issued", "revoked"], "newest first");
    assert!(rows.iter().all(|r| r["performed_by"] == json!(t.holder.id)));
    assert!(rows[0]["created_at"].as_str().unwrap().ends_with("+00:00"));
    assert_eq!(t.get(&t.plain_token, &format!("audit/{}/", t.plain.muid)).await.status, StatusCode::FORBIDDEN);
    let full_name: String = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
        .bind(&t.plain.id)
        .fetch_one(&t.t.pool)
        .await
        .unwrap();
    let res = t.get(&t.holder_token, &format!("issued-log/?search={}&perPage=100", urlencode(&full_name))).await;
    let page = res.ok();
    let row = page["data"].as_array().unwrap().iter().find(|r| r["achievement_name"] == json!(format!("{MARK}logged")));
    let row = row.expect("found by the holder's full name (W2-IGA-23)");
    assert_eq!(
        (&row["muid"], &row["user_name"], &row["is_issued"]),
        (&json!(t.plain.muid), &json!(full_name), &json!(true))
    );
    let by: String = sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?")
        .bind(&t.holder.id)
        .fetch_one(&t.t.pool)
        .await
        .unwrap();
    assert_eq!(row["issued_by"], json!(by));
    assert!(page["pagination"]["count"].as_i64().unwrap() >= 1);
    let res = t.get(&t.holder_token, &format!("issued-log/?search={}", urlencode(MARK.trim()))).await;
    assert!(
        res.ok()["data"].as_array().unwrap().iter().all(|r| r["achievement_name"].as_str().unwrap().starts_with(MARK))
    );
    t.done().await;
}

fn urlencode(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}
