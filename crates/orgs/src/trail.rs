//! The audit rows of organisation writes (`platform::audit`), written in the
//! write's transaction: creates, changes and deletes of organisations,
//! affiliations and departments, and decided organisation requests
//! (W3-ROL-23, W3-ORG-26).

use platform::audit::{self, Action, Entry};
use serde_json::Value;
use sqlx::MySqlConnection;

/// What a row is about.
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    /// The table (`entity_name`).
    pub entity: &'static str,
    /// The row's id.
    pub id: &'a str,
    /// The user the change concerns, if any.
    pub subject: Option<&'a str>,
}

/// One audit row by `actor`.
///
/// # Errors
/// A failed insert.
pub async fn record(
    conn: &mut MySqlConnection,
    action: Action,
    actor: &str,
    about: About<'_>,
    old: Option<Value>,
    new: Option<Value>,
) -> sqlx::Result<()> {
    let entry = Entry {
        action,
        actor_id: actor,
        subject_id: about.subject,
        ig_id: None,
        entity_name: about.entity,
        entity_id: about.id,
        old_data: old,
        new_data: new,
        remarks: None,
    };
    audit::record(conn, entry).await.map(|_| ())
}
