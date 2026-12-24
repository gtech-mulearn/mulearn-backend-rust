//! `DELETE dashboard/profile/` and `POST dashboard/profile/delete-code/`:
//! erasing one's own account (ADR 0012) behind the password, or a mailed
//! code for an account without one. Each test erases an account it made
//! itself, so no fixture pick meets it.

use axum::http::StatusCode;
use email_verification::errors::Code;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{Fixture, TestApp, adding_accounts, token};
use crate::email_verification::{exists, fresh_email, links, mailed_code, mailed_links, refused, wrong};

/// The erasure route (under `/api/v1/`).
const P: &str = "dashboard/profile/";
/// The code route.
const CODE: &str = "dashboard/profile/delete-code/";

/// A fresh account at `email` with `password` (hashed), if any: a public
/// profile, a Discord id, a push device, a reset link, a login OTP and a
/// profile picture, all for the erasure to take away.
async fn throwaway(t: &TestApp, email: &str, password: Option<&str>) -> Fixture {
    let id = uuid::Uuid::new_v4().to_string();
    let (muid, discord) = (format!("rs-del-{}@mulearn", &id[..8]), format!("rs-del-{}", &id[..8]));
    let hash = password.map(|p| platform::password::make_with(p, "erasesalt", 1));
    sqlx::query(
        "INSERT INTO `user` (id, full_name, muid, email, password, admin, exist_in_guild, created_at, discord_id,
                             interested_in_work, interested_in_gig_work)
         VALUES (?, 'Erase Me', ?, ?, ?, 0, 0, UTC_TIMESTAMP(), ?, 0, 0)",
    )
    .bind(&id)
    .bind(&muid)
    .bind(email)
    .bind(&hash)
    .bind(&discord)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_settings (id, user_id, is_public, is_userterms_approved, active_persona, created_by, updated_by,
                                    created_at, updated_at)
         VALUES (UUID(), ?, 1, 0, 'learner', ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(&id)
    .bind(&id)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO user_push_device (id, user_id, token, platform, last_seen_at) VALUES (UUID(), ?, ?, 'android', UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(&discord)
    .execute(&t.pool)
    .await
    .unwrap();
    mailed_links(&t.pool, &id).await;
    std::fs::create_dir_all(t.media.join("user/profile")).unwrap();
    std::fs::write(t.media.join(format!("user/profile/{id}.png")), b"me").unwrap();
    Fixture { id, muid }
}

/// Removes what [`throwaway`] and the erasure left.
async fn forget(pool: &MySqlPool, user: &Fixture) {
    sqlx::query("DELETE FROM system_action_log WHERE entity_id = ?").bind(&user.id).execute(pool).await.unwrap();
    sqlx::query("DELETE FROM `user` WHERE id = ?").bind(&user.id).execute(pool).await.unwrap();
}

/// Asserts `user` is erased by themself as ADR 0012 has it, and that their
/// token is refused at once.
async fn erased_by_self(t: &TestApp, user: &Fixture, tok: &str) {
    let row: (bool, bool, bool, bool, Option<String>) = sqlx::query_as(
        "SELECT suspended_at IS NOT NULL, suspended_by <=> id, deleted_at <=> suspended_at, deleted_by <=> id, discord_id
           FROM `user` WHERE id = ?",
    )
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(row, (true, true, true, true, None), "suspended and deleted by themself, Discord freed");
    let (devices, public): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM user_push_device WHERE user_id = ?),
                (SELECT COUNT(*) FROM user_settings WHERE user_id = ? AND is_public = 1)",
    )
    .bind(&user.id)
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!((devices, public), (0, 0), "devices go, the profile turns private");
    assert_eq!(links(&t.pool, &user.id).await, (0, 0), "reset links and login OTPs go");
    assert!(!t.media.join(format!("user/profile/{}.png", user.id)).exists(), "the picture is hidden");
    let logged: (String, String) = sqlx::query_as(
        "SELECT actor_user_id, subject_user_id FROM system_action_log WHERE action_type = 'USER_DELETE' AND entity_id = ?",
    )
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(logged, (user.id.clone(), user.id.clone()), "their own actor");
    let roles = format!(":1:verified_roles:version:{}", user.id.to_lowercase().replace('-', ""));
    assert!(exists(&roles).await, "Django's cached roles go stale");
    let res = t.get(P, Some(tok)).await;
    assert_eq!((res.status, &res.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)), "{}", res.json);
}

#[tokio::test]
async fn an_account_with_a_password_is_erased_only_with_it() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let user = throwaway(&t, &fresh_email("del-pw"), Some("right horse battery")).await;
    let tok = token(&user);
    // A code waiting for the account goes with it.
    let waiting = format!("mulearn-rs:emailcode:code:delete:{}", user.id);
    let _: () = ::redis::cmd("SET")
        .arg(&waiting)
        .arg("x")
        .arg("EX")
        .arg(60)
        .query_async(&mut crate::email_verification::redis().await)
        .await
        .unwrap();

    assert_eq!(t.json("DELETE", P, None, &json!({})).await.status, StatusCode::FORBIDDEN, "login only");
    refused(&t.json("DELETE", P, Some(&tok), &json!({})).await, Code::DeleteNeedsPassword);
    refused(&t.json("DELETE", P, Some(&tok), &json!({"code": "123456"})).await, Code::DeleteNeedsPassword);
    refused(&t.json("DELETE", P, Some(&tok), &json!({"password": "wrong horse"})).await, Code::InvalidPassword);
    refused(&t.json("POST", CODE, Some(&tok), &json!({})).await, Code::DeleteNeedsPassword);
    assert!(t.get(P, Some(&tok)).await.status.is_success(), "nothing erased yet; the profile still answers");

    let res = t.json("DELETE", P, Some(&tok), &json!({"password": "right horse battery"})).await;
    assert_eq!(res.ok(), &Value::Object(serde_json::Map::new()), "{}", res.json);
    assert_eq!(res.json["message"]["general"], json!(["User deleted successfully"]));
    erased_by_self(&t, &user, &tok).await;
    assert!(!exists(&waiting).await, "the waiting code goes");
    forget(&t.pool, &user).await;
}

#[tokio::test]
async fn an_account_without_a_password_is_erased_with_a_mailed_code() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let email = fresh_email("del-code");
    let user = throwaway(&t, &email, None).await;
    let tok = token(&user);

    refused(&t.json("DELETE", P, Some(&tok), &json!({})).await, Code::DeleteNeedsCode);
    refused(&t.json("DELETE", P, Some(&tok), &json!({"password": "anything"})).await, Code::DeleteNeedsCode);
    refused(&t.json("DELETE", P, Some(&tok), &json!({"code": "123456"})).await, Code::CodeExpired);

    let sent = t.json("POST", CODE, Some(&tok), &json!({})).await;
    let mask = email_verification::address::mask(&email);
    assert_eq!(sent.ok(), &json!({"expires_in": 600, "resend_after": 60, "sent_to": mask}), "{}", sent.json);
    let code = mailed_code(&email, "delete").await;
    let res = t.json("DELETE", P, Some(&tok), &json!({"code": wrong(&code)})).await;
    refused(&res, Code::InvalidCode);
    assert_eq!(res.response(), &json!({"attempts_left": 4}));
    assert!(t.get(P, Some(&tok)).await.status.is_success(), "a wrong code erases nothing");

    let res = t.json("DELETE", P, Some(&tok), &json!({"code": code})).await;
    assert_eq!(res.json["message"]["general"], json!(["User deleted successfully"]), "{}", res.json);
    erased_by_self(&t, &user, &tok).await;
    forget(&t.pool, &user).await;
}

#[tokio::test]
async fn a_code_for_an_address_the_account_left_erases_nothing() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let email = fresh_email("del-moved");
    let user = throwaway(&t, &email, None).await;
    let tok = token(&user);
    assert!(t.json("POST", CODE, Some(&tok), &json!({})).await.status.is_success());
    let code = mailed_code(&email, "delete").await;
    // The address moves after the code was mailed (an Admin edit, say).
    let moved = fresh_email("del-moved-to");
    sqlx::query("UPDATE `user` SET email = ? WHERE id = ?").bind(&moved).bind(&user.id).execute(&t.pool).await.unwrap();

    refused(&t.json("DELETE", P, Some(&tok), &json!({"code": code})).await, Code::CodeExpired);
    let suspended: bool = sqlx::query_scalar("SELECT suspended_at IS NOT NULL FROM `user` WHERE id = ?")
        .bind(&user.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(!suspended, "nothing erased");
    forget(&t.pool, &user).await;
}

#[tokio::test]
async fn attempts_are_limited_per_account() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let user = throwaway(&t, &fresh_email("del-limit"), Some("right horse battery")).await;
    let tok = token(&user);
    for _ in 0..10 {
        refused(&t.json("DELETE", P, Some(&tok), &json!({"password": "wrong horse"})).await, Code::InvalidPassword);
    }
    let res = t.json("DELETE", P, Some(&tok), &json!({"password": "right horse battery"})).await;
    refused(&res, Code::CodeRateLimited);
    assert!(res.response()["retry_after"].as_u64().is_some_and(|s| s > 0), "{}", res.json);
    refused(&t.json("POST", CODE, Some(&tok), &json!({})).await, Code::CodeRateLimited);
    let other = throwaway(&t, &fresh_email("del-limit-other"), None).await;
    refused(&t.json("DELETE", P, Some(&token(&other)), &json!({})).await, Code::DeleteNeedsCode);
    forget(&t.pool, &user).await;
    forget(&t.pool, &other).await;
}

#[tokio::test]
async fn the_profile_route_keeps_its_read_and_edit() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let user = throwaway(&t, &fresh_email("del-route"), Some("right horse battery")).await;
    let tok = token(&user);
    let read = t.get(P, Some(&tok)).await;
    assert_eq!(read.ok()["full_name"], "Erase Me", "{}", read.json);
    let edit = t.json("PATCH", P, Some(&tok), &json!({"full_name": "Still Here"})).await;
    assert!(edit.status.is_success(), "{}", edit.json);
    assert_eq!(t.json("PUT", P, Some(&tok), &json!({})).await.status, StatusCode::METHOD_NOT_ALLOWED);
    forget(&t.pool, &user).await;
}
