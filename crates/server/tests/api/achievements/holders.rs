//! A user's holdings: the public `list/user/{muid}/`, the marks of
//! `list/?user_id=` and `issue-vc/`.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{ACH, Ach, ISSUER, MARK, listed};
use crate::common::{PUBLIC, pick, suspended, token};

/// An active user without an Admins link whose first settings row is private.
const PRIVATE: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND (SELECT s.is_public FROM user_settings s WHERE s.user_id = u.id ORDER BY s.id LIMIT 1) = 0
    AND NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                    WHERE rl.user_id = u.id AND r.title = 'Admins')";

/// Whether `list/?user_id={target}`, as `token`, marks the `seen` achievement held.
async fn marked(t: &Ach, token: &str, target: &str) -> Value {
    let res = t.get(token, &format!("list/?user_id={target}")).await;
    listed(res.ok(), "seen").unwrap()["has_achievement"].clone()
}

#[tokio::test]
async fn the_public_list_hides_private_profiles_and_foreign_credentials() {
    let Some(t) = Ach::start().await else { return };
    let shown = pick(&t.t.pool, PUBLIC, 40).await;
    let a = t.achievement("public", true).await;
    let b = t.achievement("forged", true).await;
    t.hold(&shown, &a, &format!("{ISSUER}/cred/1")).await;
    t.hold(&shown, &b, "https://evil.example/cred/1").await;
    let res = t.t.get(&format!("{ACH}/list/user/{}/", shown.muid), None).await;
    let mine: Vec<&Value> = res
        .ok()
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["achievement"]["achievement_name"].as_str().unwrap().starts_with(MARK))
        .collect();
    assert_eq!(mine.len(), 2);
    let row = mine.iter().find(|r| r["achievement"]["id"] == json!(a)).unwrap();
    let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["id", "achievement", "is_issued", "vc_url"], "no user_id (W2-IGA-48)");
    assert_eq!(row["vc_url"], json!(format!("{ISSUER}/cred/1")));
    let inner: Vec<&str> = row["achievement"].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(inner, ["id", "achievement_name", "description", "icon", "icon_url", "level_id", "tags", "template_id"]);
    let forged = mine.iter().find(|r| r["achievement"]["id"] == json!(b)).unwrap();
    assert_eq!(forged["vc_url"], Value::Null, "a self-asserted link is not shown");
    let hidden = pick(&t.t.pool, PRIVATE, 0).await;
    t.hold(&hidden, &a, &format!("{ISSUER}/cred/2")).await;
    let private = t.t.get(&format!("{ACH}/list/user/{}/", hidden.muid), None).await;
    let unknown = t.t.get(&format!("{ACH}/list/user/no-such-muid/"), None).await;
    assert_eq!((private.status, &private.json), (unknown.status, &unknown.json), "private reads as unknown");
    unknown.assert_bad("An unexpected error occurred.");
    t.done().await;
}

#[tokio::test]
async fn holders_record_issuer_credentials_once() {
    let Some(t) = Ach::start().await else { return };
    let a = t.achievement("vc", true).await;
    let other = t.achievement("not held", true).await;
    t.hold(&t.plain, &a, "").await;
    let me = &t;
    let send = move |body: Value| async move { me.as_(&me.plain_token, "POST", "issue-vc/", &body).await };
    send(json!({"vc_url": "x"})).await.assert_bad("Achievement ID is required");
    send(json!({"achievement_id": a})).await.assert_bad("VC URL is required");
    for forged in ["https://evil.example/c", "http://vc.example/c", "https://vc.example@evil.example/c"] {
        send(json!({"achievement_id": a, "vc_url": forged}))
            .await
            .assert_bad("VC URL must be a credential link from the issuer");
    }
    let long = format!("{ISSUER}/{}", "c".repeat(90));
    send(json!({"achievement_id": a, "vc_url": long})).await.assert_bad("VC URL must be at most 100 characters");
    send(json!({"achievement_id": other, "vc_url": format!("{ISSUER}/c")}))
        .await
        .assert_bad("Achievement record not found");
    let res = send(json!({"achievement_id": a, "vc_url": format!("{ISSUER}/c/9")})).await;
    assert_eq!(res.general(), Some("Achievement issued successfully"), "{}", res.json);
    let stored: Option<String> =
        sqlx::query_scalar("SELECT vc_url FROM user_achievements_log WHERE user_id = ? AND achievement_id = ?")
            .bind(&t.plain.id)
            .bind(&a)
            .fetch_one(&t.t.pool)
            .await
            .unwrap();
    assert_eq!(stored, Some(format!("{ISSUER}/c/9")));
    send(json!({"achievement_id": a, "vc_url": format!("{ISSUER}/c/10")}))
        .await
        .assert_bad("This achievement has already been issued");
    let anon = t.t.json("POST", &format!("{ACH}/issue-vc/"), None, &json!({})).await;
    assert_eq!((anon.status, &anon.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)));
    t.done().await;
}

#[tokio::test]
async fn the_catalog_marks_holdings_only_where_the_public_list_shows_them() {
    // It suspends a seeded account: counts of every account wait for it.
    let _accounts = crate::common::adding_accounts().await;
    let Some(t) = Ach::start().await else { return };
    let seen = t.achievement("seen", false).await;
    let (shown, hidden) = (pick(&t.t.pool, PUBLIC, 40).await, pick(&t.t.pool, PRIVATE, 0).await);
    t.hold(&shown, &seen, "").await;
    t.hold(&hidden, &seen, "").await;
    assert_eq!(marked(&t, &t.plain_token, &shown.id).await, true, "a public profile");
    assert_eq!(marked(&t, &t.plain_token, &hidden.id).await, false, "a private one reads as unknown");
    assert_eq!(marked(&t, &t.plain_token, "no-such-id").await, false);
    assert_eq!(marked(&t, &token(&hidden), &hidden.id).await, true, "one's own");
    assert_eq!(marked(&t, &t.holder_token, &hidden.id).await, true, "an achievement manager sees all");
    suspended(&t.t.pool, &shown.id, true).await;
    let gone = marked(&t, &t.plain_token, &shown.id).await;
    suspended(&t.t.pool, &shown.id, false).await;
    assert_eq!(gone, false, "a suspended profile is not shown");
    t.done().await;
}

#[tokio::test]
async fn recording_a_credential_waits_for_the_holder() {
    // It suspends a seeded account: counts of every account wait for it.
    let _accounts = crate::common::adding_accounts().await;
    let Some(t) = Ach::start().await else { return };
    let a = t.achievement("vc locked", true).await;
    t.hold(&t.plain, &a, "").await;
    let body = json!({"achievement_id": a, "vc_url": format!("{ISSUER}/c/1")});
    let path = format!("{ACH}/issue-vc/");
    let res = t.t.gone_once_locked(&t.plain.id, "POST", &path, Some(&t.plain_token), &body).await;
    res.assert_bad("User not found");
    let url: Option<String> =
        sqlx::query_scalar("SELECT vc_url FROM user_achievements_log WHERE user_id = ? AND achievement_id = ?")
            .bind(&t.plain.id)
            .bind(&a)
            .fetch_one(&t.t.pool)
            .await
            .unwrap();
    assert_eq!(url.as_deref(), Some(""), "nothing recorded for a suspended holder");
    t.done().await;
}
