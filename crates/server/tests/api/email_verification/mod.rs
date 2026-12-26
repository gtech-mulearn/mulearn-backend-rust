//! Email verification: the signup codes (`register/email-code/…`) and the
//! account routes (`email-verification/…`). Codes are read back from the
//! mails queued on the test broker; Redis is the bench instance.

mod account;
mod change;
mod signup;

use email_verification::errors::Code;
use serde_json::Value;
use sqlx::MySqlPool;

use crate::common::{Res, cache, wait_for_mail};

/// The account routes' prefix (under `/api/v1/`).
pub const V: &str = "email-verification";

/// The code last mailed to `email`, after checking what it is for.
pub async fn mailed_code(email: &str, purpose: &str) -> String {
    let context = wait_for_mail("code.html", email).await;
    assert_eq!((&context["purpose"], &context["minutes"]), (&Value::from(purpose), &Value::from(10)), "{context}");
    context["code"].as_str().unwrap().to_owned()
}

/// A wrong guess at `code`.
pub fn wrong(code: &str) -> &'static str {
    if code == "000000" { "111111" } else { "000000" }
}

/// Asserts a refusal with `code`'s status, `error_code` and text.
#[track_caller]
pub fn refused(res: &Res, code: Code) {
    assert_eq!(res.status.as_u16(), code.status(), "{}", res.json);
    assert_eq!(
        (&res.json["hasError"], &res.json["statusCode"], &res.json["message"]["error_code"]),
        (&Value::Bool(true), &Value::from(code.status()), &Value::from(code.key())),
        "{}",
        res.json
    );
    assert_eq!(res.general(), Some(code.message()));
}

/// An address no account has.
pub fn fresh_email(tag: &str) -> String {
    format!("rs-ev-{tag}-{}@example.com", uuid::Uuid::new_v4().simple())
}

/// A connection to the test apps' Redis.
pub async fn redis() -> redis::aio::MultiplexedConnection {
    redis::Client::open(cache()).unwrap().get_multiplexed_async_connection().await.unwrap()
}

/// Whether Redis holds `key`.
pub async fn exists(key: &str) -> bool {
    redis::cmd("EXISTS").arg(key).query_async::<i64>(&mut redis().await).await.unwrap() == 1
}

/// Deletes `keys` (a test that sends again at once clears the resend slot).
pub async fn delete(keys: &[String]) {
    let _: () = redis::cmd("DEL").arg(keys).query_async(&mut redis().await).await.unwrap();
}

/// A user's address and its proof, to restore after a test.
#[derive(Debug, sqlx::FromRow)]
pub struct Saved {
    email: String,
    email_verified_at: Option<chrono::NaiveDateTime>,
    email_verified_via: Option<String>,
    password: Option<String>,
}

/// Reads what [`restore`] puts back.
pub async fn save(pool: &MySqlPool, user_id: &str) -> Saved {
    sqlx::query_as("SELECT email, email_verified_at, email_verified_via, password FROM `user` WHERE id = ?")
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Puts `saved` back.
pub async fn restore(pool: &MySqlPool, user_id: &str, saved: &Saved) {
    sqlx::query(
        "UPDATE `user` SET email = ?, email_verified_at = ?, email_verified_via = ?, password = ? WHERE id = ?",
    )
    .bind(&saved.email)
    .bind(saved.email_verified_at)
    .bind(&saved.email_verified_via)
    .bind(&saved.password)
    .bind(user_id)
    .execute(pool)
    .await
    .unwrap();
}

/// Sets `user_id`'s address, proof and password for a test.
pub async fn set_user(pool: &MySqlPool, user_id: &str, email: &str, via: Option<&str>, password: Option<&str>) {
    sqlx::query(
        "UPDATE `user` SET email = ?, email_verified_at = IF(? IS NULL, NULL, UTC_TIMESTAMP()), email_verified_via = ?,
         password = ? WHERE id = ?",
    )
    .bind(email)
    .bind(via)
    .bind(via)
    .bind(password)
    .bind(user_id)
    .execute(pool)
    .await
    .unwrap();
}

/// `user_id`'s address and proof as stored.
pub async fn proof(pool: &MySqlPool, user_id: &str) -> (String, bool, Option<String>) {
    let (email, at, via): (String, Option<chrono::NaiveDateTime>, Option<String>) =
        sqlx::query_as("SELECT email, email_verified_at, email_verified_via FROM `user` WHERE id = ?")
            .bind(user_id)
            .fetch_one(pool)
            .await
            .unwrap();
    (email, at.is_some(), via)
}

/// A reset link and a login OTP for `user_id`, as the old inbox got them.
pub async fn mailed_links(pool: &MySqlPool, user_id: &str) {
    sqlx::query("INSERT INTO forgot_password (id, user_id, expiry, created_at) VALUES (UUID(), ?, UTC_TIMESTAMP() + INTERVAL 1 HOUR, UTC_TIMESTAMP())")
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO otp_verification (id, user_id, otp, expiry, created_at) VALUES (UUID(), ?, 123456, UTC_TIMESTAMP() + INTERVAL 1 HOUR, UTC_TIMESTAMP())")
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
}

/// How many reset links and login OTPs `user_id` has.
pub async fn links(pool: &MySqlPool, user_id: &str) -> (i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM forgot_password WHERE user_id = ?), (SELECT COUNT(*) FROM otp_verification WHERE user_id = ?)",
    )
    .bind(user_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Makes `user_id`'s address proven, with a reset link, a login OTP and a
/// waiting account code in its inbox; answers the code's key.
pub async fn proven_with_mail(pool: &MySqlPool, user_id: &str) -> String {
    sqlx::query("UPDATE `user` SET email_verified_at = UTC_TIMESTAMP(), email_verified_via = 'account' WHERE id = ?")
        .bind(user_id)
        .execute(pool)
        .await
        .unwrap();
    mailed_links(pool, user_id).await;
    let waiting = format!("mulearn-rs:emailcode:code:account:{user_id}");
    let _: () =
        ::redis::cmd("SET").arg(&waiting).arg("x").arg("EX").arg(60).query_async(&mut redis().await).await.unwrap();
    waiting
}

/// An Admin's move of the address: the new one is unproven, what the old
/// inbox got is revoked, and the old inbox is told.
pub async fn the_move_took_the_proof(pool: &MySqlPool, user_id: &str, (old, new): (&str, &str), waiting: &str) {
    assert_eq!(proof(pool, user_id).await, (new.to_owned(), false, None), "a new address is unproven");
    assert_eq!(links(pool, user_id).await, (0, 0), "what the old inbox got is revoked");
    assert!(!exists(waiting).await, "the waiting code goes");
    let notice = wait_for_mail("email_changed.html", old).await;
    assert_eq!(notice["new_email_masked"], email_verification::address::mask(new), "{notice}");
}
