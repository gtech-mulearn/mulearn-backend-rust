//! `POST register/`: signup. Every account a test creates has a fresh
//! address and a unique name, and is removed again with
//! [`accounts::register::create::undo`].

mod checks;
mod classic;
mod google;

use email_verification::token;
use platform::Core;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{Pending, Res, TestApp};

/// The route (under `/api/v1/`).
pub const PATH: &str = "register/";

/// A test app whose signup limit does not get in a test's way, with its
/// shared dependencies.
pub async fn app() -> Option<(Core, TestApp)> {
    let p = Pending::new(&[("MULEARN_RS_THROTTLE_FACTOR", "100")]).await?;
    let core = p.core().await;
    Some((core, p.start().await))
}

/// A name no other test uses, so its muid stem is free.
pub fn name(tag: &str) -> String {
    format!("Rs Signup {tag} {}", &uuid::Uuid::new_v4().simple().to_string()[..12])
}

/// A signup token for `email`, as `register/email-code/verify/` gives one.
pub fn proof(core: &Core, email: &str) -> String {
    token::make(&core.settings.secret_key, email, chrono::Utc::now().timestamp())
}

/// A Google `tempToken` for the fake authserver: the profile it answers.
pub fn google_token(email: &str, full_name: Option<&str>, verified: bool) -> String {
    json!({"email": email, "fullName": full_name, "email_verified": verified}).to_string()
}

/// `role.id` of `title`.
pub async fn role_id(pool: &MySqlPool, title: &str) -> String {
    sqlx::query_scalar("SELECT id FROM role WHERE title = ? ORDER BY id LIMIT 1")
        .bind(title)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `(id, muid)` of the account with exactly `email`.
pub async fn account(pool: &MySqlPool, email: &str) -> Option<(String, String)> {
    sqlx::query_as("SELECT id, muid FROM `user` WHERE CAST(email AS BINARY) = CAST(? AS BINARY)")
        .bind(email)
        .fetch_optional(pool)
        .await
        .unwrap()
}

/// Removes the account a test signed up with `email`, if any.
pub async fn forget(pool: &MySqlPool, email: &str) {
    if let Some((id, _)) = account(pool, email).await {
        sqlx::query("DELETE FROM user_referral_link WHERE referral_id = ?").bind(&id).execute(pool).await.unwrap();
        sqlx::query("DELETE FROM mucoin_invite_log WHERE user_id = ?").bind(&id).execute(pool).await.unwrap();
        accounts::register::create::undo(pool, &id).await.unwrap();
    }
}

/// Rows of `table` written since `since` whose `user_id` no account has.
pub async fn orphans_since(pool: &MySqlPool, table: &str, since: chrono::NaiveDateTime) -> i64 {
    let sql = format!(
        "SELECT COUNT(*) FROM {table} t WHERE t.created_at >= ?
            AND NOT EXISTS (SELECT 1 FROM `user` u WHERE u.id = t.user_id)"
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(since).fetch_one(pool).await.unwrap()
}

/// A 400's field errors (`message` without `general`), after checking
/// that `general` is empty.
#[track_caller]
pub fn fields(res: &Res) -> Value {
    assert_eq!(res.status, 400, "{}", res.json);
    let mut message = res.json["message"].clone();
    let general = message.as_object_mut().and_then(|m| m.remove("general"));
    assert_eq!(general, Some(json!([])), "{}", res.json);
    message
}

/// What signup wrote for `user_id`, in one object.
pub async fn rows(pool: &MySqlPool, user_id: &str) -> Value {
    type Row = (
        Option<String>,
        bool,
        Option<String>,
        Option<String>,
        bool,
        i64,
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let r: Row = sqlx::query_as(
        "SELECT u.email_verified_via, u.email_verified_at IS NOT NULL, u.gender, CAST(u.dob AS CHAR),
                u.password IS NULL,
                (SELECT COUNT(*) FROM wallet w WHERE w.user_id = u.id AND w.karma = 0 AND w.coin = 0),
                (SELECT COUNT(*) FROM socials s WHERE s.user_id = u.id),
                (SELECT CONCAT(s.active_persona, '/', IFNULL(s.preferred_mentor_tier, '-'), '/', s.is_public)
                   FROM user_settings s WHERE s.user_id = u.id),
                (SELECT CONCAT(lv.level_order, '/', l.grit) FROM user_lvl_link l JOIN level lv ON lv.id = l.level_id
                  WHERE l.user_id = u.id),
                (SELECT GROUP_CONCAT(CONCAT(r.title, '/', l.verified) ORDER BY r.title)
                   FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = u.id),
                (SELECT GROUP_CONCAT(CONCAT(l.ig_id, '/', l.assignment_type) ORDER BY l.ig_id)
                   FROM user_ig_link l WHERE l.user_id = u.id),
                (SELECT GROUP_CONCAT(CONCAT(l.referral_id, '/', l.is_coin)) FROM user_referral_link l WHERE l.user_id = u.id)
           FROM `user` u WHERE u.id = ?",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap();
    json!({
        "via": r.0, "proven": r.1, "gender": r.2, "dob": r.3, "no_password": r.4, "wallets": r.5, "socials": r.6,
        "settings": r.7, "level": r.8, "roles": r.9, "groups": r.10, "referral": r.11,
    })
}
