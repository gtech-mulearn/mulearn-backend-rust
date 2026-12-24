//! The password-reset trio (`identity::reset`): forgot-password, verify-token
//! and reset-password.

use serde_json::json;
use sqlx::MySqlPool;

use super::{U, bare, lock};
use crate::common::{Pending, TestApp, adding_accounts, drop_account, throwaway, wait_for_task};
use crate::email_verification::{proof, restore, save};

async fn tokens(pool: &MySqlPool, user: &str) -> Vec<String> {
    sqlx::query_scalar("SELECT id FROM forgot_password WHERE user_id = ? ORDER BY created_at, id")
        .bind(user)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn add_token(pool: &MySqlPool, user: &str, seconds_left: i64) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO forgot_password (id, user_id, expiry, created_at)
         VALUES (?, ?, UTC_TIMESTAMP() + INTERVAL ? SECOND, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(user)
    .bind(seconds_left)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn forgot_password_answers_alike_and_caps_each_account() {
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let _lock = lock().await;
    let user = bare(&t.pool, 5).await;
    let path = format!("{U}/forgot-password/");
    let sent = "If an account exists for this email or μID, a password reset link has been sent.";
    for body in
        [json!({}), json!({"emailOrMuid": "   "}), json!({"emailOrMuid": 7}), json!({"emailOrMuid": "x".repeat(256)})]
    {
        t.json("POST", &path, None, &body).await.assert_bad("emailOrMuid is required");
    }
    assert_eq!(t.json("POST", &path, None, &json!({"emailOrMuid": "nobody@nowhere.test"})).await.general(), Some(sent));

    sqlx::query("DELETE FROM forgot_password WHERE user_id = ?").bind(&user.id).execute(&t.pool).await.unwrap();
    core.django_cache.delete(&[&format!("pwreset:main:{}", user.id)]).await;
    for _ in 0..4 {
        let res = t.json("POST", &path, None, &json!({"emailOrMuid": format!(" {} ", user.muid)})).await;
        assert_eq!(res.general(), Some(sent));
    }
    let made = tokens(&t.pool, &user.id).await.len();
    if core.django_cache.connection().is_some() {
        assert_eq!(made, 3, "three mails an hour");
    } else {
        assert_eq!(made, 4, "no cache: the cap fails open");
    }
    // Each link is mailed through Celery, as Django's `send_email.delay`.
    let email: String =
        sqlx::query_scalar("SELECT email FROM user WHERE id = ?").bind(&user.id).fetch_one(&t.pool).await.unwrap();
    for token in tokens(&t.pool, &user.id).await {
        let args = json!([{"email": email, "token": token}, "Password Reset Requested", ["forgot_password.html"]]);
        wait_for_task("mu_celery.task.send_email", &args).await;
    }
    sqlx::query("DELETE FROM forgot_password WHERE user_id = ?").bind(&user.id).execute(&t.pool).await.unwrap();
    core.django_cache.delete(&[&format!("pwreset:main:{}", user.id)]).await;
}

#[tokio::test]
async fn forgot_password_limits_each_client() {
    let Some(t) = TestApp::start().await else { return };
    let path = format!("{U}/forgot-password/");
    for _ in 0..10 {
        assert_eq!(t.json("POST", &path, None, &json!({})).await.status, 400);
    }
    assert_eq!(t.json("POST", &path, None, &json!({})).await.status, 429);
}

#[tokio::test]
async fn a_link_resets_once_and_takes_every_other_link_with_it() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let user = bare(&t.pool, 6).await;
    let saved = save(&t.pool, &user.id).await;
    let verify = |token: &str| format!("{U}/reset-password/verify-token/{token}/");
    let reset = |token: &str| format!("{U}/reset-password/{token}/");

    t.json("POST", &verify("no-such-token"), None, &json!({})).await.assert_bad("Invalid Token");
    let old = add_token(&t.pool, &user.id, -5).await;
    t.json("POST", &verify(&old), None, &json!({})).await.assert_bad("Link is expired");
    assert_eq!(tokens(&t.pool, &user.id).await, Vec::<String>::new(), "an expired link is deleted");
    let old = add_token(&t.pool, &user.id, -5).await;
    t.json("POST", &reset(&old), None, &json!({"password": "long enough"})).await.assert_bad("Link is expired");
    assert_eq!(tokens(&t.pool, &user.id).await, Vec::<String>::new());

    let first = add_token(&t.pool, &user.id, 600).await;
    let second = add_token(&t.pool, &user.id, 600).await;
    assert_eq!(t.json("POST", &verify(&second), None, &json!({})).await.ok(), &json!({"muid": user.muid}));
    for (body, error) in [
        (json!({}), "This field is required."),
        (json!({"password": null}), "This field may not be null."),
        (json!({"password": "short"}), "Ensure this field has at least 8 characters."),
        (json!({"password": "          "}), "This field may not be blank."),
    ] {
        let res = t.json("POST", &reset(&second), None, &body).await;
        assert_eq!(res.status, 400, "{}", res.json);
        assert_eq!(res.response(), &json!({"password": [error]}));
    }
    t.json("POST", &reset("no-such-token"), None, &json!({})).await.assert_bad("Invalid Token");
    // An account erased while the link waited for its row sets no password (W2-USR-35).
    let _adding = adding_accounts().await;
    let gone = throwaway(&t.pool, "reset").await;
    let link = add_token(&t.pool, &gone.id, 600).await;
    let late = json!({"password": "too late now"});
    let res = t.gone_once_locked(&gone.id, "POST", &reset(&link), None, &late).await;
    let set: Option<String> =
        sqlx::query_scalar("SELECT password FROM `user` WHERE id = ?").bind(&gone.id).fetch_one(&t.pool).await.unwrap();
    sqlx::query("DELETE FROM forgot_password WHERE user_id = ?").bind(&gone.id).execute(&t.pool).await.unwrap();
    drop_account(&t.pool, &gone).await;
    res.assert_bad("Invalid Token");
    assert_eq!(set, None, "no password set");

    sqlx::query("UPDATE `user` SET email_verified_at = NULL, email_verified_via = NULL WHERE id = ?")
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = t.json("POST", &reset(&second), None, &json!({"password": " new pass "})).await;
    assert_eq!(res.general(), Some("New Password Saved Successfully"));
    let after = proof(&t.pool, &user.id).await;
    assert_eq!((after.1, after.2.as_deref()), (true, Some("password_reset")), "the link reached the current inbox");
    let hash: String =
        sqlx::query_scalar("SELECT password FROM `user` WHERE id = ?").bind(&user.id).fetch_one(&t.pool).await.unwrap();
    assert!(platform::password::check(" new pass ", &hash), "stored as typed");
    assert_eq!(tokens(&t.pool, &user.id).await, Vec::<String>::new(), "every link of the user is spent");
    t.json("POST", &reset(&first), None, &json!({"password": "another one"})).await.assert_bad("Invalid Token");

    // A proven address keeps the proof it has.
    sqlx::query("UPDATE `user` SET email_verified_via = 'account' WHERE id = ?")
        .bind(&user.id)
        .execute(&t.pool)
        .await
        .unwrap();
    let third = add_token(&t.pool, &user.id, 600).await;
    t.json("POST", &reset(&third), None, &json!({"password": "another one"})).await.ok();
    assert_eq!(proof(&t.pool, &user.id).await.2.as_deref(), Some("account"));

    restore(&t.pool, &user.id, &saved).await;
}
