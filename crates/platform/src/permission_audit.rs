//! The access audit (`access_audit`, alter 2.09; roles-as-data plan, 5):
//! every change to roles, grants and role links, with the state before and
//! after, written in the transaction that makes the change.

use serde_json::Value;
use sqlx::MySqlConnection;

/// One audited change.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AuditEntry<'a> {
    /// Who made it; `None` for the server itself (the seed, break glass).
    pub actor: Option<&'a str>,
    /// What was done, such as `role.create` or `seed`.
    pub action: &'a str,
    /// The role it concerns, if any.
    pub role_id: Option<&'a str>,
    /// The person it concerns, if any.
    pub user_id: Option<&'a str>,
    /// The state before.
    pub before: Option<Value>,
    /// The state after.
    pub after: Option<Value>,
    /// Why, when the editor asks for a reason.
    pub reason: Option<&'a str>,
    /// The entry this one reverses, for an undo.
    pub undoes: Option<&'a str>,
}

/// Writes `entry` and returns its id.
///
/// # Errors
/// A failed insert.
pub async fn record(conn: &mut MySqlConnection, entry: &AuditEntry<'_>) -> sqlx::Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO access_audit (id, actor_id, action, role_id, user_id, before_state, after_state, reason, undoes, \
         created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(6))",
    )
    .bind(&id)
    .bind(entry.actor)
    .bind(entry.action)
    .bind(entry.role_id)
    .bind(entry.user_id)
    .bind(entry.before.as_ref().map(Value::to_string))
    .bind(entry.after.as_ref().map(Value::to_string))
    .bind(entry.reason)
    .bind(entry.undoes)
    .execute(conn)
    .await?;
    Ok(id)
}
