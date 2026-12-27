//! Admin user management, the erasure: `DELETE dashboard/user/{id}/`.

use axum::http::StatusCode;
use serde_json::json;

use super::{U, bare, lock};
use crate::common::{Pending, TestApp, admin, token};
use crate::email_verification::{exists, links, proven_with_mail, restore, save};

#[tokio::test]
async fn an_erased_account_is_hidden_not_deleted() {
    // Erasing and restoring changes who counts as active: tests that count
    // every account wait (`users::admin_read` compares the list's count).
    let _accounts = crate::common::adding_accounts().await;
    let Some(first) = TestApp::start().await else { return };
    let _lock = lock().await;
    let (user, system) = (bare(&first.pool, 24).await, bare(&first.pool, 25).await);
    drop(first);
    let t = Pending::new(&[("SYSTEM_ADMIN_ID", &system.id)]).await.unwrap().start().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let saved: (Option<String>, Option<bool>) = sqlx::query_as(
        "SELECT u.discord_id, (SELECT s.is_public FROM user_settings s WHERE s.user_id = u.id LIMIT 1) FROM `user` u WHERE u.id = ?",
    )
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    std::fs::create_dir_all(t.media.join("user/profile")).unwrap();
    std::fs::write(t.media.join(format!("user/profile/{}.png", user.id)), b"me").unwrap();
    // A Discord id to free and a phone to forget.
    let discord = format!("erase-{}", &user.id[..8]);
    sqlx::query("UPDATE `user` SET discord_id = ? WHERE id = ?")
        .bind(&discord)
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO user_push_device (id, user_id, token, platform, last_seen_at) VALUES (UUID(), ?, ?, 'android', UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(&discord)
    .execute(&t.pool)
    .await
    .unwrap();
    // Reset links, a login OTP and a waiting code, all to go.
    let proven = save(&t.pool, &user.id).await;
    let waiting = proven_with_mail(&t.pool, &user.id).await;
    let erased = token(&user);
    assert!(t.get("dashboard/profile/", Some(&erased)).await.status.is_success(), "active before");

    let res = t.json("DELETE", &format!("{U}/{}/", admin.id), Some(&tok), &json!({})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(users::admin::remove::SELF)));
    let res = t.json("DELETE", &format!("{U}/{}/", system.id), Some(&tok), &json!({})).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(users::admin::remove::SYSTEM)));
    let res = t.json("DELETE", &format!("{U}/{}/", user.id), Some(&tok), &json!({})).await;
    assert_eq!(res.general(), Some("User deleted successfully"), "{}", res.json);
    let row: (bool, bool, bool, bool, Option<String>) = sqlx::query_as(
        "SELECT suspended_at IS NOT NULL, suspended_by <=> id, deleted_at <=> suspended_at, deleted_by <=> id, discord_id
           FROM `user` WHERE id = ?",
    )
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(row, (true, true, true, true, None));
    let devices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_push_device WHERE user_id = ?")
        .bind(&user.id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(devices, 0, "push devices go");
    let public: Vec<bool> = sqlx::query_scalar("SELECT is_public FROM user_settings WHERE user_id = ?")
        .bind(&user.id)
        .fetch_all(&t.pool)
        .await
        .unwrap();
    assert!(public.iter().all(|p| !p));
    assert!(!t.media.join(format!("user/profile/{}.png", user.id)).exists());
    assert_eq!(std::fs::read_dir(t.media.join("hidden/user/profile")).unwrap().count(), 1);
    let logged: (String, String) = sqlx::query_as(
        "SELECT actor_user_id, subject_user_id FROM system_action_log WHERE action_type = 'USER_DELETE' AND entity_id = ?",
    )
    .bind(&user.id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(logged, (admin.id.clone(), user.id.clone()));
    assert_eq!(links(&t.pool, &user.id).await, (0, 0), "reset links and OTPs go");
    assert!(!exists(&waiting).await, "the waiting code goes");
    let res = t.get("dashboard/profile/", Some(&erased)).await;
    assert_eq!((res.status, &res.json["statusCode"]), (StatusCode::FORBIDDEN, &json!(1000)), "refused at once");
    t.json("DELETE", &format!("{U}/{}/", user.id), Some(&tok), &json!({}))
        .await
        .assert_bad(users::admin::remove::NOT_FOUND);
    t.get(&format!("{U}/{}/", user.id), Some(&tok)).await.assert_bad(users::admin::NOT_AVAILABLE);

    sqlx::query(
        "UPDATE `user` SET suspended_at = NULL, suspended_by = NULL, deleted_at = NULL, deleted_by = NULL, discord_id = ?
          WHERE id = ?",
    )
    .bind(&saved.0)
    .bind(&user.id)
    .execute(&t.pool)
    .await
    .unwrap();
    if let Some(p) = saved.1 {
        sqlx::query("UPDATE user_settings SET is_public = ? WHERE user_id = ?")
            .bind(p)
            .bind(&user.id)
            .execute(&t.pool)
            .await
            .unwrap();
    }
    sqlx::query("DELETE FROM system_action_log WHERE entity_id = ?").bind(&user.id).execute(&t.pool).await.unwrap();
    restore(&t.pool, &user.id, &proven).await;
}
