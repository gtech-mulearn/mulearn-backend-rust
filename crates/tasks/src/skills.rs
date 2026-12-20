//! A task's skills (`task_skill_link`).
//!
//! The staff form takes `skill_ids` as a JSON list, a JSON string holding a
//! list, or in a form body a repeated key or one JSON string (W2-TSK-15:
//! Django dropped the form's list). Unknown and inactive ids are dropped, as
//! in Django; the IG-lead form refuses them instead.

use platform::form::Body;
use platform::sql::{IDS, fetch_in, marks, rows};
use platform::time::now_micros;
use serde_json::Value;
use sqlx::MySqlConnection;

/// The ids in `value`: a list, or text holding a JSON list.
fn ids_of(value: &Value) -> Option<Vec<String>> {
    let items = match value {
        Value::Array(items) => items.clone(),
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Array(items)) => items,
            _ => return None,
        },
        _ => return None,
    };
    Some(items.iter().map(platform::py::to_str).collect())
}

/// The `skill_ids` of a staff body; `None` when missing or unreadable.
///
/// ```
/// use platform::form::Body;
/// use serde_json::json;
/// let body = |v: serde_json::Value| Body::from_json(v.as_object().unwrap().clone());
/// assert_eq!(tasks::skills::staff_ids(&body(json!({"skill_ids": ["a", "b"]}))), Some(vec!["a".into(), "b".into()]));
/// assert_eq!(tasks::skills::staff_ids(&body(json!({"skill_ids": "[\"a\"]"}))), Some(vec!["a".into()]));
/// assert_eq!(tasks::skills::staff_ids(&body(json!({"skill_ids": "a,b"}))), None);
/// assert_eq!(tasks::skills::staff_ids(&body(json!({}))), None);
/// ```
pub fn staff_ids(body: &Body) -> Option<Vec<String>> {
    if body.is_form() {
        let values = body.list("skill_ids")?.ok()?;
        if let [one] = values.as_slice()
            && let Some(ids) = ids_of(one)
        {
            return Some(ids);
        }
        return Some(values.iter().map(platform::py::to_str).collect());
    }
    ids_of(body.get("skill_ids")?)
}

/// Replaces `task`'s skill links with the active skills among `ids`, in
/// one delete, one lookup and one insert.
pub async fn replace(conn: &mut MySqlConnection, task: &str, ids: &[String], by: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM task_skill_link WHERE task_id = ?").bind(task).execute(&mut *conn).await?;
    let found: Vec<(String,)> =
        fetch_in(&mut *conn, &format!("SELECT id FROM skill WHERE is_active = 1 AND id IN ({IDS})"), &[], ids).await?;
    if found.is_empty() {
        return Ok(());
    }
    let sql = format!(
        "INSERT INTO task_skill_link (id, task_id, skill_id, created_by, created_at) VALUES {}",
        rows(found.len(), 5)
    );
    let now = now_micros();
    let mut insert = sqlx::query(sqlx::AssertSqlSafe(sql));
    for (skill,) in &found {
        insert = insert.bind(uuid::Uuid::new_v4().to_string()).bind(task).bind(skill).bind(by).bind(now);
    }
    insert.execute(conn).await?;
    Ok(())
}

/// The active skills among `ids` (deduplicated, trimmed), or the ids that
/// are unknown or inactive, in the order given: the IG-lead rule.
pub async fn active_or_unknown(
    conn: &mut MySqlConnection,
    ids: &[String],
) -> sqlx::Result<Result<Vec<String>, Vec<String>>> {
    let mut wanted: Vec<String> = Vec::new();
    for id in ids.iter().map(|s| platform::py::strip(s)).filter(|s| !s.is_empty()) {
        if !wanted.iter().any(|w| w == id) {
            wanted.push(id.to_owned());
        }
    }
    if wanted.is_empty() {
        return Ok(Ok(wanted));
    }
    let sql = format!("SELECT id FROM skill WHERE is_active = 1 AND id IN ({})", marks(wanted.len()));
    let mut q = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql));
    for id in &wanted {
        q = q.bind(id);
    }
    let active = q.fetch_all(conn).await?;
    let unknown: Vec<String> = wanted.iter().filter(|w| !active.iter().any(|a| a == *w)).cloned().collect();
    Ok(if unknown.is_empty() { Ok(wanted) } else { Err(unknown) })
}
