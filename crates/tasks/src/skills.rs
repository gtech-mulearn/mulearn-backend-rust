//! A task's skills (`task_skill_link`).
//!
//! The staff form takes `skill_ids` as a JSON list, a JSON string holding a
//! list, or in a form body a repeated key or one JSON string (W2-TSK-15:
//! Django dropped the form's list). Unknown and inactive ids are dropped, as
//! in Django; the IG-lead form refuses them instead. Either form takes at
//! most [`MAX_SKILLS`] ids (W2-TSK-30).

use std::collections::HashSet;

use platform::form::Body;
use platform::sql::{IDS, fetch_in, rows};
use platform::time::now_micros;
use serde::Serialize;
use serde_json::Value;
use sqlx::MySqlConnection;

/// Most skill ids one task form takes.
pub const MAX_SKILLS: usize = 100;

/// DRF's refusal of a list over [`MAX_SKILLS`], or `None`.
///
/// ```
/// let ids = vec![String::from("s"); 101];
/// assert_eq!(tasks::skills::too_many(&ids).as_deref(), Some("Ensure this field has no more than 100 elements."));
/// assert_eq!(tasks::skills::too_many(&ids[..100]), None);
/// ```
pub fn too_many(ids: &[String]) -> Option<String> {
    (ids.len() > MAX_SKILLS).then(|| format!("Ensure this field has no more than {MAX_SKILLS} elements."))
}

/// A skill linked to a task, as the task lists show it.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Linked {
    /// The task it is linked to.
    #[serde(skip)]
    pub task_id: String,
    /// The skill.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its code.
    pub code: String,
}

/// The skills linked to `tasks`, in link order, in one query.
pub async fn of_tasks<'c, E>(exec: E, tasks: &[&str]) -> sqlx::Result<Vec<Linked>>
where
    E: sqlx::Executor<'c, Database = sqlx::MySql>,
{
    let sql = format!(
        "SELECT k.task_id, s.id, s.name, s.code FROM task_skill_link k JOIN skill s ON s.id = k.skill_id
         WHERE k.task_id IN ({IDS}) ORDER BY k.task_id, k.id"
    );
    fetch_in(exec, &sql, &[], tasks).await
}

/// The skills of `task` among `all`.
pub fn of<'a>(all: &'a [Linked], task: &str) -> Vec<&'a Linked> {
    all.iter().filter(|s| s.task_id == task).collect()
}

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
    let mut seen = HashSet::new();
    let wanted: Vec<String> = ids
        .iter()
        .map(|s| platform::py::strip(s))
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .map(str::to_owned)
        .collect();
    let sql = format!("SELECT id FROM skill WHERE is_active = 1 AND id IN ({IDS})");
    let active: HashSet<String> =
        fetch_in::<(String,), _>(conn, &sql, &[], &wanted).await?.into_iter().map(|(id,)| id).collect();
    let unknown: Vec<String> = wanted.iter().filter(|w| !active.contains(*w)).cloned().collect();
    Ok(if unknown.is_empty() { Ok(wanted) } else { Err(unknown) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_keeps_the_task_s_links_in_order() {
        let l =
            |t: &str, id: &str| Linked { task_id: t.into(), id: id.into(), name: String::new(), code: String::new() };
        let all = [l("a", "1"), l("b", "2"), l("a", "3")];
        let ids: Vec<&str> = of(&all, "a").iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["1", "3"]);
        assert_eq!(of(&all, "c").len(), 0);
        assert_eq!(serde_json::to_value(&all[0]).ok(), Some(serde_json::json!({"id": "1", "name": "", "code": ""})));
    }
}
