//! Role management (`dashboard/roles/*`): the list and CSV, role writes, a
//! role's holders and bulk removal.
//!
//! Each test makes its own roles, titled with a fresh [`mark`], and its own
//! holders ([`throwaway`](crate::common::throwaway) accounts), and removes
//! them, their links, grants and audit rows when it ends.

mod bulk;
mod excel;
mod grants;
mod many;
mod reads;
mod writes;

use sqlx::MySqlPool;

use crate::common::Fixture;

/// The routes' prefix (under `/api/v1/`).
pub const R: &str = "dashboard/roles";

/// A title prefix no other test or seed row uses.
pub fn mark() -> String {
    format!("W3T{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// A role titled `title`, made by `by`; its id.
pub async fn role(pool: &MySqlPool, title: &str, by: &Fixture) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at, is_execom_role)
         VALUES (?, ?, 'test role', ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP(), 0)",
    )
    .bind(&id)
    .bind(title)
    .bind(&by.id)
    .bind(&by.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// A global link of `user` to role `role_id`; its id.
pub async fn link(pool: &MySqlPool, user: &Fixture, role_id: &str, verified: bool) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary)
         VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP(), 1, 0)",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(role_id)
    .bind(verified)
    .bind(&user.id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// The id of the role titled exactly `title`.
pub async fn role_id(pool: &MySqlPool, title: &str) -> String {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id, title FROM role WHERE title = ?").bind(title).fetch_all(pool).await.unwrap();
    rows.into_iter().find(|(_, t)| t == title).unwrap().0
}

/// The roles titled `mark...`, with their links, grants and audit rows.
pub async fn drop_marked(pool: &MySqlPool, mark: &str) {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM role WHERE title LIKE ?")
        .bind(format!("{mark}%"))
        .fetch_all(pool)
        .await
        .unwrap();
    if ids.is_empty() {
        return;
    }
    for sql in [
        "DELETE FROM system_action_log WHERE entity_name = 'role' AND entity_id IN ({ids})",
        "DELETE FROM dynamic_role WHERE role IN ({ids})",
        "DELETE FROM user_role_link WHERE role_id IN ({ids})",
        "DELETE FROM role WHERE id IN ({ids})",
    ] {
        platform::sql::query_in(sql, &[], &ids).execute(pool).await.unwrap();
    }
}

/// `(action, actor, old_data, new_data)` of the audit rows about `entity_id`.
pub async fn audits(pool: &MySqlPool, entity_id: &str) -> Vec<(String, String, Option<String>, Option<String>)> {
    sqlx::query_as(
        "SELECT action_type, actor_user_id, CAST(old_data AS CHAR), CAST(new_data AS CHAR) FROM system_action_log
          WHERE entity_id = ? ORDER BY created_at, id",
    )
    .bind(entity_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// `user`'s full name.
pub async fn name(pool: &MySqlPool, user: &Fixture) -> String {
    sqlx::query_scalar("SELECT full_name FROM `user` WHERE id = ?").bind(&user.id).fetch_one(pool).await.unwrap()
}
