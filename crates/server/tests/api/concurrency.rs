//! Concurrent writes by one user (a double-clicked save, a retrying client).
//!
//! The per-operation benchmark sent 16 parallel `PATCH ig-edit/` for one user
//! and got MySQL deadlocks (error 1213) on 98% of them: two transactions
//! rewrote the same link rows in different orders. Every profile write now
//! locks the user's row first, so the saves queue. Users at offsets 509-511.

use axum::body::Body;
use axum::http::{StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::common::{PUBLIC, TestApp, pick, request, token};

const P: &str = "dashboard/profile";
const BURST: usize = 12;

/// Sends `BURST` identical JSON requests at once; returns their statuses.
async fn burst(t: &TestApp, method: &str, path: &str, tok: &str, body: &Value) -> Vec<StatusCode> {
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..BURST {
        let app = t.app.clone();
        let req = request(method, path, Some(tok))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        set.spawn(async move { app.oneshot(req).await.unwrap().status() });
    }
    set.join_all().await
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
