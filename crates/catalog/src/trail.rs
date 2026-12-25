//! The audit rows of catalogue writes (`platform::audit`): skills,
//! categories, task channels and settings, each written in its write's
//! transaction, so the change and its row commit or roll back together.

use platform::audit::{self, Action, Entry};
use serde_json::{Map, Value};
use sqlx::MySqlConnection;

/// What a row is about: the table (`entity_name`) and the row's id.
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    /// The table.
    pub entity: &'static str,
    /// The row's id (a setting's key).
    pub id: &'a str,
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
    audit::record(conn, entry(action, actor, about, old, new)).await.map(|_| ())
}

/// The entry [`record`] writes.
fn entry<'a>(action: Action, actor: &'a str, about: About<'a>, old: Option<Value>, new: Option<Value>) -> Entry<'a> {
    Entry {
        action,
        actor_id: actor,
        subject_id: None,
        ig_id: None,
        entity_name: about.entity,
        entity_id: about.id,
        old_data: old,
        new_data: new,
        remarks: None,
    }
}

/// The fields of `new` whose value differs from `old`'s, each side as its
/// own object: what an edit audits. `None` when nothing changed.
///
/// ```
/// use serde_json::json;
/// let old = json!({"name": "a", "code": "B"});
/// let new = json!({"name": "a", "code": "C"});
/// assert_eq!(catalog::trail::changes(&old, &new), Some((json!({"code": "B"}), json!({"code": "C"}))));
/// assert_eq!(catalog::trail::changes(&old, &old), None);
/// ```
pub fn changes(old: &Value, new: &Value) -> Option<(Value, Value)> {
    let (Some(old), Some(new)) = (old.as_object(), new.as_object()) else { return None };
    let mut before = Map::new();
    let mut after = Map::new();
    for (key, value) in new {
        let was = old.get(key).unwrap_or(&Value::Null);
        if was != value {
            before.insert(key.clone(), was.clone());
            after.insert(key.clone(), value.clone());
        }
    }
    (!after.is_empty()).then(|| (Value::Object(before), Value::Object(after)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_entry_names_its_table_and_row_only() {
        let e = entry(Action::SkillDelete, "u1", About { entity: "skill", id: "s1" }, Some(json!({"a": 1})), None);
        assert_eq!((e.actor_id, e.entity_name, e.entity_id), ("u1", "skill", "s1"));
        assert_eq!((e.subject_id, e.ig_id, e.remarks), (None, None, None));
        assert_eq!((e.old_data, e.new_data), (Some(json!({"a": 1})), None));
    }

    #[test]
    fn changes_keep_only_changed_fields_and_a_new_field_was_null() {
        let (before, after) = changes(&json!({"a": 1}), &json!({"a": 1, "b": 2})).unwrap();
        assert_eq!((before, after), (json!({"b": null}), json!({"b": 2})));
        assert_eq!(changes(&json!(1), &json!({"a": 1})), None);
    }
}
