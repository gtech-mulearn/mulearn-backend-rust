//! Concurrent writes by one user (a double-clicked save, a retrying client).
//!
//! The per-operation benchmark sent 16 parallel `PATCH ig-edit/` for one user
//! and got MySQL deadlocks (error 1213) on 98% of them: two transactions
//! rewrote the same link rows in different orders. Every profile write now
//! locks the user's row first, so the saves queue. Users at offsets 509-511.
//! Connections run at READ COMMITTED, so writes by different users take no
//! gap locks ([ADR 0034](../../../../docs/adr/0034-read-committed-like-django.md)).

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::common::{PUBLIC, TestApp, at_once, pick, token};

const P: &str = "dashboard/profile";
const BURST: usize = 12;

/// Sends `BURST` identical JSON requests at once; returns their statuses.
async fn burst(t: &TestApp, method: &str, path: &str, tok: &str, body: &Value) -> Vec<StatusCode> {
    at_once(t, method, path, vec![(tok.to_owned(), body.clone()); BURST]).await
}

async fn count(t: &TestApp, sql: &'static str, user: &str) -> i64 {
    sqlx::query_scalar::<_, i64>(sql).bind(user).fetch_one(&t.pool).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_interest_group_saves_all_succeed() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 509).await;
    let igs: Vec<String> =
        sqlx::query_scalar("SELECT id FROM interest_group ORDER BY id LIMIT 2").fetch_all(&t.pool).await.unwrap();
    let statuses = burst(&t, "PATCH", &format!("{P}/ig-edit/"), &token(&user), &json!({"interest_group": igs})).await;
    assert!(statuses.iter().all(|s| *s == StatusCode::OK), "{statuses:?}");
    let links =
        count(&t, "SELECT COUNT(*) FROM user_ig_link WHERE user_id = ? AND assignment_type = 'LEARNER'", &user.id)
            .await;
    assert_eq!(links, 2, "one learner link per interest group, whatever the order of the saves");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_social_saves_keep_one_row() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 510).await;
    sqlx::query("DELETE FROM socials WHERE user_id = ?").bind(&user.id).execute(&t.pool).await.unwrap();
    let body = json!({"github": "burst-gh", "linkedin": "burst-li"});
    let statuses = burst(&t, "PUT", &format!("{P}/socials/edit/"), &token(&user), &body).await;
    assert!(statuses.iter().all(|s| *s == StatusCode::OK), "{statuses:?}");
    assert_eq!(count(&t, "SELECT COUNT(*) FROM socials WHERE user_id = ?", &user.id).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_community_saves_all_succeed() {
    let Some(t) = TestApp::start().await else { return };
    let user = pick(&t.pool, PUBLIC, 511).await;
    let communities: Vec<String> =
        sqlx::query_scalar("SELECT id FROM organization WHERE org_type = 'Community' ORDER BY id LIMIT 2")
            .fetch_all(&t.pool)
            .await
            .unwrap();
    let statuses = burst(&t, "PATCH", &format!("{P}/"), &token(&user), &json!({"communities": communities})).await;
    assert!(statuses.iter().all(|s| *s == StatusCode::OK), "{statuses:?}");
    let links = count(
        &t,
        "SELECT COUNT(*) FROM user_organization_link l JOIN organization o ON o.id = l.org_id
         WHERE l.user_id = ? AND o.org_type = 'Community'",
        &user.id,
    )
    .await;
    assert_eq!(usize::try_from(links).unwrap(), communities.len());
}

/// Connections run at Django's READ COMMITTED (ADR 0034): under REPEATABLE
/// READ, two users changing college at once deadlocked on a gap of the
/// `user_organization_link.user_id` index.
#[tokio::test]
async fn connections_read_committed_like_django() {
    let Some(t) = TestApp::start().await else { return };
    let level: String = sqlx::query_scalar("SELECT @@transaction_isolation").fetch_one(&t.pool).await.unwrap();
    assert_eq!(level, platform::db::ISOLATION);
    let mut tx = t.pool.begin().await.unwrap();
    let level: String = sqlx::query_scalar("SELECT @@transaction_isolation").fetch_one(&mut *tx).await.unwrap();
    assert_eq!(level, "READ-COMMITTED");
    tx.rollback().await.unwrap();
}
