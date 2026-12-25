//! Rows for the part 2 tests: sessions and their seats, the links that
//! put a learner in an audience, and opportunities.

use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::Fixture;

/// A session of `by` made directly, starting `from` hours from now and
/// ending `to` hours from now, with its creator's MENTOR seat; its id.
#[allow(clippy::too_many_arguments)]
pub async fn session(
    pool: &MySqlPool,
    by: &Fixture,
    kind: &str,
    entity: &str,
    status: &str,
    (from, to): (i64, i64),
    cap: Option<i64>,
    title: &str,
) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mentorship_session (id, entity_id, title, mode, starts_at, ends_at, meeting_link, status,
                                         created_by, created_at, updated_by, updated_at, max_participants,
                                         is_deleted, session_type, is_recurring)
         VALUES (?, ?, ?, 'ONLINE', UTC_TIMESTAMP() + INTERVAL ? HOUR, UTC_TIMESTAMP() + INTERVAL ? HOUR,
                 'https://meet.example.org/x', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP(), ?, 0, ?, 0)",
    )
    .bind(&id)
    .bind(entity)
    .bind(title)
    .bind(from)
    .bind(to)
    .bind(status)
    .bind(&by.id)
    .bind(&by.id)
    .bind(cap)
    .bind(kind)
    .execute(pool)
    .await
    .unwrap();
    seat(pool, &id, by, "MENTOR").await;
    id
}

/// A seat of `user` in `session`; its id.
pub async fn seat(pool: &MySqlPool, session: &str, user: &Fixture, role: &str) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO mentorship_session_user_link (id, session_id, user_id, participant_role, created_at)
         VALUES (?, ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(session)
    .bind(&user.id)
    .bind(role)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// The `(user, role)` seats of `session`, by user then role.
pub async fn seats(pool: &MySqlPool, session: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT user_id, CAST(participant_role AS CHAR) FROM mentorship_session_user_link WHERE session_id = ?
         ORDER BY user_id, participant_role",
    )
    .bind(session)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Makes `user` a learner of interest group `ig`.
pub async fn ig_member(pool: &MySqlPool, user: &Fixture, ig: &str) {
    sqlx::query(
        "INSERT INTO user_ig_link (id, user_id, ig_id, assignment_type, is_active, created_by, created_at)
         VALUES (UUID(), ?, ?, 'LEARNER', 1, ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(ig)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// A verified membership of `user` in organisation `org`.
pub async fn member(pool: &MySqlPool, user: &Fixture, org: &str) {
    sqlx::query(
        "INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
         VALUES (UUID(), ?, ?, 1, ?, UTC_TIMESTAMP())",
    )
    .bind(&user.id)
    .bind(org)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
}

/// Turns `user`'s mentor profile on or off (Admin deactivation).
pub async fn set_active(pool: &MySqlPool, user: &Fixture, on: bool) {
    sqlx::query("UPDATE user_mentor SET is_active = ? WHERE user_id = ?")
        .bind(on)
        .bind(&user.id)
        .execute(pool)
        .await
        .unwrap();
}

/// One column of one row, as text.
pub async fn cell(pool: &MySqlPool, table: &str, column: &str, id: &str) -> Option<String> {
    let sql = format!("SELECT CAST({column} AS CHAR) FROM {table} WHERE id = ?");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(pool).await.unwrap()
}

/// The ids in a paged answer's `data`.
pub fn ids(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect()
}

/// A session body for `session/create/` or a student request, starting
/// `hours` from now for an hour.
pub fn session_body(kind: &str, entity: &str, title: &str, hours: i64) -> Value {
    let at = |h: i64| (chrono::Utc::now() + chrono::Duration::hours(h)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
    json!({
        "session_type": kind, "entity_id": entity, "title": title, "mode": "ONLINE",
        "starts_at": at(hours), "ends_at": at(hours + 1),
    })
}

/// The `OPPORTUNITY_POST` rows about `id`: their `new_data`, oldest first
/// (rows of one second in any order).
pub async fn posts(pool: &MySqlPool, id: &str) -> Vec<Value> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT CAST(new_data AS CHAR) FROM system_action_log WHERE entity_id = ? AND action_type = 'OPPORTUNITY_POST'
         ORDER BY created_at, id",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap();
    rows.iter().map(|r| serde_json::from_str(r).unwrap()).collect()
}
