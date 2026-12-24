//! Writes that find their account suspended or erased once they hold its
//! row are refused and write nothing (ADR 0012): the token check is cached
//! and ran before, so only the check under the row lock can see it. Each
//! test uses a throwaway account, so no other test's pick shifts.

use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{Fixture, TestApp, adding_accounts, admin, drop_account, throwaway, token};

/// The first id of `sql`'s rows.
async fn first(pool: &MySqlPool, sql: &str) -> String {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap()
}

/// Rows of `table` that belong to `user`.
async fn rows_of(pool: &MySqlPool, table: &str, user: &Fixture) -> i64 {
    let sql = format!("SELECT COUNT(*) FROM {table} WHERE user_id = ?");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&user.id).fetch_one(pool).await.unwrap()
}

/// Sends `(method, path, body)` for a throwaway account (as itself, or as an
/// Admin when `by_admin`) that goes while the request waits for its row;
/// the answer and how many rows of `table` the account then has.
async fn gone(
    t: &TestApp,
    by_admin: bool,
    method: &str,
    path: &str,
    body: impl Fn(&Fixture) -> Value,
    table: &str,
) -> (crate::common::Res, i64) {
    let _adding = adding_accounts().await;
    let user = throwaway(&t.pool, "gone").await;
    let tok = if by_admin { token(&admin(&t.pool).await) } else { token(&user) };
    let res = t.gone_once_locked(&user.id, method, path, Some(&tok), &body(&user)).await;
    let left = rows_of(&t.pool, table, &user).await;
    drop_account(&t.pool, &user).await;
    (res, left)
}

#[tokio::test]
async fn profile_writes_refuse_an_account_gone_meanwhile() {
    let Some(t) = TestApp::start().await else { return };
    let (res, left) =
        gone(&t, false, "PUT", "dashboard/profile/socials/edit/", |_| json!({"github": "late"}), "socials").await;
    res.assert_bad(profile::users::NO_USER);
    assert_eq!(left, 0, "no socials row");
    let (res, _) = gone(&t, false, "PATCH", "dashboard/profile/", |_| json!({}), "user_role_link").await;
    res.assert_bad("User Not Exists");
    let ig = first(&t.pool, "SELECT id FROM interest_group ORDER BY id LIMIT 1").await;
    let body = |_: &Fixture| json!({"interest_group": [ig]});
    let (res, left) = gone(&t, false, "PATCH", "dashboard/profile/ig-edit/", body, "user_ig_link").await;
    res.assert_bad(profile::users::NO_USER);
    assert_eq!(left, 0, "no group");
}

#[tokio::test]
async fn achievement_writes_refuse_an_account_gone_meanwhile() {
    let Some(t) = TestApp::start().await else { return };
    let achievement = first(&t.pool, "SELECT id FROM achievement ORDER BY id LIMIT 1").await;
    let path = format!("dashboard/achievement/claim/{achievement}/");
    let (res, left) = gone(&t, false, "POST", &path, |_| json!({}), "user_achievements_log").await;
    res.assert_bad(achievements::board::NO_USER);
    assert_eq!(left, 0);
    let target = |u: &Fixture| json!({"muid": u.muid, "achievement_id": achievement, "reason": "late"});
    for route in ["manual-issue/", "revoke/"] {
        let path = format!("dashboard/achievement/{route}");
        let (res, left) = gone(&t, true, "POST", &path, target, "user_achievements_log").await;
        res.assert_bad(achievements::board::NO_USER);
        assert_eq!(left, 0, "{route}");
    }
}

#[tokio::test]
async fn joining_a_group_refuses_an_account_gone_meanwhile() {
    let Some(t) = TestApp::start().await else { return };
    let ig = first(&t.pool, "SELECT id FROM interest_group WHERE status = 'active' ORDER BY id LIMIT 1").await;
    let path = format!("dashboard/ig/{ig}/join/");
    let (res, left) = gone(&t, false, "POST", &path, |_| Value::Null, "user_ig_link").await;
    res.assert_bad(groups::members::NO_USER);
    assert_eq!(left, 0);
}

#[tokio::test]
async fn notification_writes_refuse_an_account_gone_meanwhile() {
    let Some(t) = TestApp::start().await else { return };
    let device =
        |u: &Fixture| json!({"token": format!("gone:{}{}", u.id.replace('-', ""), "a".repeat(8)), "platform": "web"});
    let (res, left) = gone(&t, false, "POST", "push/devices/", device, "user_push_device").await;
    res.assert_bad(platform::db::NO_USER);
    assert_eq!(left, 0, "no device");
    let quiet = |_: &Fixture| json!({"engagement_enabled": false});
    let (res, left) = gone(&t, false, "PATCH", "push/preferences/", quiet, "user_push_preference").await;
    res.assert_bad(platform::db::NO_USER);
    assert_eq!(left, 0, "no preferences");
    for (method, path) in [("PATCH", "notification/read-all/"), ("DELETE", "notification/delete/all/")] {
        let (res, left) = gone(&t, false, method, path, |_| json!({}), "broadcast_notification_read").await;
        res.assert_bad(platform::db::NO_USER);
        assert_eq!(left, 0, "{path}: no receipts");
    }
}

#[tokio::test]
async fn an_account_is_active_until_either_suspension_column_is_set() {
    let Some(t) = TestApp::start().await else { return };
    let _adding = adding_accounts().await;
    let user = throwaway(&t.pool, "active").await;
    let state = |set: &'static str| {
        let (pool, id) = (t.pool.clone(), user.id.clone());
        async move {
            let sql = format!("UPDATE `user` SET suspended_at = NULL, suspended_by = NULL{set} WHERE id = ?");
            sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&id).execute(&pool).await.unwrap();
            let mut tx = pool.begin().await.unwrap();
            let locked = platform::db::lock_user(&mut tx, &id).await.unwrap();
            tx.rollback().await.unwrap();
            (platform::db::is_active(&pool, &id).await.unwrap(), locked.is_active())
        }
    };
    assert_eq!(state("").await, (true, true));
    assert_eq!(state(", suspended_at = UTC_TIMESTAMP()").await, (false, false));
    assert_eq!(state(", suspended_by = id").await, (false, false));
    assert_eq!(state("").await, (true, true));
    assert!(!platform::db::is_active(&t.pool, "no-such-user").await.unwrap());
    drop_account(&t.pool, &user).await;
}
