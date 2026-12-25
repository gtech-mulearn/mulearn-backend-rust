//! Referrals (`dashboard/referral/`): the accounts one referred, and the
//! invite mail (W4-CAT-7, W4-CAT-10, W4-CAT-11): throttled, answered alike
//! for registered and new addresses with mail only to new ones, a known
//! `invite_type` only, and the μCoin spent once.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::catalog::{drop_tasks, hidden_task, mark};
use crate::common::{
    Fixture, TestApp, adding_accounts, at_once, drop_account, queued, throwaway, token, wait_for_mail,
};

const P: &str = "dashboard/referral";
const BAD_EMAIL: &str =
    "Sorry, but it seems like this email is either invalid or already associated with an existing user.";

/// A wallet of `user` with this karma and these coins.
async fn wallet(pool: &MySqlPool, user: &Fixture, karma: i64, coin: f64) {
    sqlx::query(
        "INSERT INTO wallet (id, user_id, karma, coin, created_by, updated_by, created_at, updated_at)
         VALUES (UUID(), ?, ?, ?, ?, ?, '2026-01-02 03:04:05', '2026-01-02 03:04:05')",
    )
    .bind(&user.id)
    .bind(karma)
    .bind(coin)
    .bind(&user.id)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// Removes the accounts and every row these tests give them.
async fn drop_all(pool: &MySqlPool, users: &[&Fixture]) {
    for u in users {
        for sql in [
            "DELETE FROM user_referral_link WHERE user_id = ? OR referral_id = ?",
            "DELETE FROM wallet WHERE user_id = ? OR user_id = ?",
            "DELETE FROM user_lvl_link WHERE user_id = ? OR user_id = ?",
            "DELETE FROM mucoin_invite_log WHERE user_id = ? OR user_id = ?",
            "DELETE FROM mucoin_activity_log WHERE user_id = ? OR user_id = ?",
        ] {
            sqlx::query(sql).bind(&u.id).bind(&u.id).execute(pool).await.unwrap();
        }
        drop_account(pool, u).await;
    }
}

/// A fresh address no account has.
fn fresh() -> String {
    format!("rs-ref-{}@example.com", &uuid::Uuid::new_v4().simple().to_string()[..10])
}

#[tokio::test]
async fn the_list_shows_whom_the_caller_referred_oldest_first() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let (by, a, b) = (throwaway(pool, "rfl").await, throwaway(pool, "rfl").await, throwaway(pool, "rfl").await);
    for (user, when) in [(&a, "2026-01-02 00:00:00"), (&b, "2026-01-01 00:00:00")] {
        sqlx::query(
            "INSERT INTO user_referral_link (id, user_id, referral_id, is_coin, created_by, updated_by, created_at, updated_at)
             VALUES (UUID(), ?, ?, 0, ?, ?, ?, ?)",
        )
        .bind(&user.id)
        .bind(&by.id)
        .bind(&user.id)
        .bind(&user.id)
        .bind(when)
        .bind(when)
        .execute(pool)
        .await
        .unwrap();
    }
    wallet(pool, &a, 42, 0.0).await;
    let (level, name): (String, String) =
        sqlx::query_as("SELECT id, name FROM `level` ORDER BY id LIMIT 1").fetch_one(pool).await.unwrap();
    sqlx::query(
        "INSERT INTO user_lvl_link (id, user_id, level_id, created_by, updated_by, created_at, updated_at)
         VALUES (UUID(), ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&b.id)
    .bind(&level)
    .bind(&b.id)
    .bind(&b.id)
    .execute(pool)
    .await
    .unwrap();
    let res = t.get(&format!("{P}/"), Some(&token(&by))).await;
    let row = |u: &Fixture, karma: i64, level: Value| json!({"id": u.id, "full_name": "Throwaway", "muid": u.muid, "karma": karma, "level": level});
    assert_eq!(res.ok(), &json!([row(&b, 0, json!(name)), row(&a, 42, Value::Null)]));
    assert_eq!(t.get(&format!("{P}/"), Some(&token(&a))).await.ok(), &json!([]));
    assert_eq!(t.get(&format!("{P}/"), None).await.json["statusCode"], 1000);
    drop_all(pool, &[&a, &b, &by]).await;
}

#[tokio::test]
async fn sends_answer_alike_mail_only_new_addresses_and_are_throttled() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let (by, other) = (throwaway(pool, "rfs").await, throwaway(pool, "rfs").await);
    let tok = token(&by);
    let send = |body: Value| {
        let (t, tok) = (&t, tok.clone());
        async move { t.json("POST", &format!("{P}/send-referral/"), Some(&tok), &body).await }
    };
    send(json!({})).await.assert_bad(BAD_EMAIL);
    send(json!({"email": "nobody@", "invite_type": "Karma"})).await.assert_bad(BAD_EMAIL);
    let new = fresh();
    send(json!({"email": new, "invite_type": "karma"})).await.assert_bad("invite_type must be Karma or Mucoin.");

    let registered: String =
        sqlx::query_scalar("SELECT email FROM `user` WHERE id = ?").bind(&other.id).fetch_one(pool).await.unwrap();
    let known = send(json!({"email": registered.to_uppercase(), "invite_type": "Karma"})).await;
    let unknown = send(json!({"email": format!(" {} ", new.to_uppercase()), "invite_type": "Karma"})).await;
    assert_eq!(unknown.general(), Some("Invited successfully"), "{}", unknown.json);
    assert_eq!((known.status, &known.bytes), (unknown.status, &unknown.bytes), "the same answer either way");
    let context = wait_for_mail("user_referral.html", &new).await;
    assert_eq!(context, json!({"full_name": "Throwaway", "email": new, "muid": by.muid}));
    let mails = queued("mu_celery.task.send_email").await;
    assert!(!mails.iter().any(|m| m[0]["email"] == json!(registered)), "no mail to a registered address");

    // Five sends an hour, refused or not.
    let res = send(json!({"email": fresh(), "invite_type": "Karma"})).await;
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS, "{}", res.json);
    drop_all(pool, &[&by, &other]).await;
}

#[tokio::test]
async fn a_mucoin_invite_spends_one_coin_once_and_touches_nothing_else() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let by = throwaway(pool, "rfm").await;
    let tok = token(&by);
    wallet(pool, &by, 7, 1.0).await;
    let state = || async {
        sqlx::query_as::<_, (i64, f32, chrono::NaiveDateTime)>(
            "SELECT karma, coin, updated_at FROM wallet WHERE user_id = ?",
        )
        .bind(&by.id)
        .fetch_one(pool)
        .await
        .unwrap()
    };
    let new = fresh();
    let body = json!({"email": new, "invite_type": "Mucoin"});
    let path = format!("{P}/send-referral/");
    let have_task: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM task_list WHERE title = 'mucoin')")
        .fetch_one(pool)
        .await
        .unwrap();
    let mut made = Vec::new();
    if !have_task {
        t.json("POST", &path, Some(&tok), &body).await.assert_bad("Mucoin invites are not available.");
        assert_eq!(state().await.1, 1.0, "nothing spent");
        let task = hidden_task(pool, &by, &mark("rfm"), None).await;
        sqlx::query("UPDATE task_list SET title = 'mucoin' WHERE id = ?").bind(&task).execute(pool).await.unwrap();
        made.push(task);
    }
    let task: String = sqlx::query_scalar("SELECT id FROM task_list WHERE title = 'mucoin' ORDER BY id LIMIT 1")
        .fetch_one(pool)
        .await
        .unwrap();

    let mut statuses: Vec<u16> =
        at_once(&t, "POST", &path, vec![(tok.clone(), body.clone()), (tok.clone(), body.clone())])
            .await
            .iter()
            .map(StatusCode::as_u16)
            .collect();
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 400], "one coin, one invite");
    let (karma, coin, updated_at) = state().await;
    assert_eq!(
        (karma, coin, updated_at.to_string().as_str()),
        (7, 0.0, "2026-01-02 03:04:05"),
        "only the coin changes"
    );
    let codes: Vec<(String, String)> =
        sqlx::query_as("SELECT email, invite_code FROM mucoin_invite_log WHERE user_id = ?")
            .bind(&by.id)
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(codes.len(), 1);
    assert_eq!(codes[0].0, new);
    let debits: Vec<(f32, String, String)> =
        sqlx::query_as("SELECT coin, status, task_id FROM mucoin_activity_log WHERE user_id = ?")
            .bind(&by.id)
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(debits, [(1.0, "Debit".to_owned(), task)]);
    let context = wait_for_mail("mucoin.html", &new).await;
    assert_eq!(context["invite_code"], json!(codes[0].1));
    t.json("POST", &path, Some(&tok), &json!({"email": fresh(), "invite_type": "Mucoin"}))
        .await
        .assert_bad("You Don't have enough mucoins");
    drop_tasks(pool, &made).await;
    drop_all(pool, &[&by]).await;
}
