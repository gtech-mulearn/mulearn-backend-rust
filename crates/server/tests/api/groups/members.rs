//! Joining and leaving interest groups as a learner.

use axum::http::StatusCode;
use chrono::Timelike;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{IG, LONE, drop_igs, insert_ig, serial};
use crate::common::{Fixture, TestApp, admin, pick, token};

const MARK: &str = "W2G members ";

/// Removes the learner links and group levels the user gave themselves.
async fn tidy(pool: &MySqlPool, users: &[&Fixture]) {
    drop_igs(pool, MARK).await;
    for user in users {
        for sql in [
            "DELETE FROM user_ig_link WHERE user_id = ? AND created_by = user_id",
            "DELETE FROM user_ig_lvl_link WHERE user_id = ? AND created_by = user_id",
        ] {
            sqlx::query(sql).bind(&user.id).execute(pool).await.unwrap();
        }
    }
}

/// The caller's learner link to `ig`: `(id, is_active, assigned_by, unassigned_at)`.
async fn link(pool: &MySqlPool, user: &Fixture, ig: &str) -> Option<(String, bool, Option<String>, Option<String>)> {
    sqlx::query_as(
        "SELECT id, is_active, assigned_by, CAST(unassigned_at AS CHAR) FROM user_ig_link
         WHERE user_id = ? AND ig_id = ? AND assignment_type = 'LEARNER'",
    )
    .bind(&user.id)
    .bind(ig)
    .fetch_optional(pool)
    .await
    .unwrap()
}

/// How many groups the user may join: 3, or 6 from level 5.
async fn limit(pool: &MySqlPool, user: &Fixture) -> usize {
    let order: Option<i32> = sqlx::query_scalar(
        "SELECT lv.level_order FROM user_lvl_link l JOIN level lv ON lv.id = l.level_id WHERE l.user_id = ? ORDER BY l.id LIMIT 1",
    )
    .bind(&user.id)
    .fetch_optional(pool)
    .await
    .unwrap();
    if order.is_some_and(|o| o >= 5) { 6 } else { 3 }
}

fn general(res: &crate::common::Res) -> Value {
    res.json["message"]["general"].clone()
}

#[tokio::test]
async fn learners_join_within_their_limit_and_leave() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let user = pick(pool, LONE, 0).await;
    tidy(pool, &[&user]).await;
    let tok = token(&user);
    let max = limit(pool, &user).await;
    let active: Vec<String> = sqlx::query_scalar("SELECT id FROM interest_group WHERE status = 'active' ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap();
    let join = async |ig: &str| t.json("POST", &format!("{IG}/{ig}/join/"), Some(&tok), &Value::Null).await;
    let leave = async |ig: &str| t.json("DELETE", &format!("{IG}/{ig}/leave/"), Some(&tok), &Value::Null).await;

    let res = join(&active[0]).await;
    assert_eq!(general(&res), json!(["Joined Interest Group successfully"]), "{}", res.json);
    let (first, on, by, _) = link(pool, &user, &active[0]).await.unwrap();
    assert!(on && by.as_deref() == Some(user.id.as_str()));
    let level: i32 = sqlx::query_scalar(
        "SELECT lv.level_order FROM user_ig_lvl_link l JOIN level lv ON lv.id = l.level_id WHERE l.user_id = ? AND l.ig_id = ?",
    )
    .bind(&user.id)
    .bind(&active[0])
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(level, 1, "a new group starts at level 1");
    assert_eq!(general(&join(&active[0]).await), json!(["Already joined this Interest Group"]));
    for ig in &active[1..max] {
        assert_eq!(join(ig).await.status, StatusCode::OK);
    }
    join(&active[max]).await.assert_bad(&format!("Cannot join more than {max} interest groups"));
    assert!(link(pool, &user, &active[max]).await.is_none());

    let admin = admin(pool).await;
    let closed = insert_ig(pool, &format!("{MARK}closed"), "WGM", "inactive", &admin.id, &json!([])).await;
    join(&closed).await.assert_bad("Interest Group not found or inactive");
    join(&uuid::Uuid::new_v4().to_string()).await.assert_bad("Interest Group not found or inactive");

    // Leave in the second half of a second: the stamp is cut to the second
    // before it (Django's), where the column alone would round up.
    while !(600..800).contains(&chrono::Utc::now().timestamp_subsec_millis()) {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let before = chrono::Utc::now().naive_utc();
    let res = leave(&active[0]).await;
    let after = chrono::Utc::now().naive_utc();
    assert_eq!(general(&res), json!(["Left Interest Group successfully"]));
    let (id, on, _, gone) = link(pool, &user, &active[0]).await.unwrap();
    assert!(!on && id == first);
    let gone = chrono::NaiveDateTime::parse_from_str(&gone.unwrap(), "%Y-%m-%d %H:%M:%S").unwrap();
    let floor = |t: chrono::NaiveDateTime| t.with_nanosecond(0).unwrap();
    assert!(floor(before) <= gone && gone <= floor(after), "stamped to the second: {gone} not in {before}..{after}");
    assert_eq!(general(&leave(&active[0]).await), json!(["Already left this Interest Group"]));
    assert_eq!(general(&leave(&closed).await), json!(["Already left this Interest Group"]));
    assert_eq!(general(&join(&active[0]).await), json!(["Joined Interest Group successfully"]));
    let (again, on, _, gone) = link(pool, &user, &active[0]).await.unwrap();
    assert!(on && again == first && gone.is_none(), "the old link is used again");

    let res = t.json("POST", &format!("{IG}/{}/leave/", active[0]), Some(&tok), &Value::Null).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
    let res = t.json("DELETE", &format!("{IG}/{}/join/", active[1]), Some(&tok), &Value::Null).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
    let res = t.json("POST", &format!("{IG}/{}/join/", active[0]), None, &Value::Null).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    tidy(pool, &[&user]).await;
}

#[tokio::test]
async fn two_joins_at_once_never_pass_the_limit() {
    let _serial = serial().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let user = pick(pool, LONE, 1).await;
    tidy(pool, &[&user]).await;
    let tok = token(&user);
    let max = limit(pool, &user).await;
    let active: Vec<String> = sqlx::query_scalar("SELECT id FROM interest_group WHERE status = 'active' ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap();
    for ig in &active[..max - 1] {
        assert_eq!(t.json("POST", &format!("{IG}/{ig}/join/"), Some(&tok), &Value::Null).await.status, StatusCode::OK);
    }
    let a = t.spawn_json("POST", &format!("{IG}/{}/join/", active[max - 1]), Some(&tok), &Value::Null);
    let b = t.spawn_json("POST", &format!("{IG}/{}/join/", active[max]), Some(&tok), &Value::Null);
    let mut statuses = vec![a.await.unwrap().status, b.await.unwrap().status];
    statuses.sort_unstable();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::BAD_REQUEST]);
    let joined: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_ig_link WHERE user_id = ? AND assignment_type = 'LEARNER' AND is_active = 1",
    )
    .bind(&user.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(joined, max as i64);
    tidy(pool, &[&user]).await;
}
