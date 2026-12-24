//! Task routes that read twice in one request take one database connection
//! at a time. With a pool of one, a request that took a second connection
//! while holding the first waited out the pool's 5-second acquire timeout
//! and failed with 500; under load every request held that way could stall
//! the whole pool.

use axum::http::StatusCode;
use serde_json::json;

use super::{Staff, T, cleanup, insert_task};

const MARK: &str = "#w2-onecon-";

#[tokio::test]
async fn a_staff_event_check_and_a_task_history_need_one_connection() {
    let Some(s) = Staff::start_with(2, &[("MULEARN_RS_DB_MAX_CONNECTIONS", "1")]).await else { return };
    let pool = &s.t.pool;
    cleanup(pool, MARK).await;
    let admin = Some(s.admin_token.as_str());
    let ty: String = sqlx::query_scalar("SELECT id FROM task_type WHERE title NOT LIKE '#w2%' ORDER BY id LIMIT 1")
        .fetch_one(pool)
        .await
        .unwrap();
    let body = json!({"hashtag": format!("{MARK}a"), "title": "x", "type": ty,
                      "event_id": "6f1c2d3e-0000-4000-8000-0000000000ab"});
    let res = s.t.json("POST", &format!("{T}/"), admin, &body).await;
    assert_eq!(
        res.json["message"]["event_id"],
        json!(["Selected event does not exist or is not accessible."]),
        "the event is checked on the write's own connection: {}",
        res.json
    );
    let id = insert_task(pool, &format!("{MARK}b"), &s.admin.id, &s.admin.id, "pending").await;
    let res = s.t.get(&format!("dashboard/ig/tasks/{id}/history/"), admin).await;
    assert_eq!(res.status, StatusCode::OK, "the history page holds one connection at a time: {}", res.json);
    cleanup(pool, MARK).await;
}
