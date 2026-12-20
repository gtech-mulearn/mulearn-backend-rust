//! Column writes on `task_list`: validated values and the one `UPDATE`
//! that applies them.

use chrono::NaiveDateTime;
use sqlx::MySqlConnection;

/// A column value to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Val {
    /// Text or null.
    Text(Option<String>),
    /// An integer or null.
    Int(Option<i64>),
    /// A boolean.
    Bool(bool),
    /// A naive UTC datetime or null.
    Time(Option<NaiveDateTime>),
}

/// A validated body: the columns to write, in field order.
#[derive(Debug, Default)]
pub struct Changes {
    /// `(column, value)` pairs.
    pub set: Vec<(&'static str, Val)>,
}

impl Changes {
    /// The value given for `column`.
    pub fn get(&self, column: &str) -> Option<&Val> {
        self.set.iter().find(|(c, _)| *c == column).map(|(_, v)| v)
    }

    /// Sets `column`, replacing an earlier value.
    pub fn put(&mut self, column: &'static str, value: Val) {
        self.set.retain(|(c, _)| *c != column);
        self.set.push((column, value));
    }

    /// The `event_id` given, if any (`Some(None)` clears it).
    pub fn event_id(&self) -> Option<Option<&str>> {
        match self.get("event_id") {
            Some(Val::Text(v)) => Some(v.as_deref()),
            _ => None,
        }
    }
}

/// A query with one more bound value.
type Query<'q> = sqlx::query::Query<'q, sqlx::MySql, sqlx::mysql::MySqlArguments>;

/// Binds `value` to the next `?` of `q`.
pub fn bind<'q>(q: Query<'q>, value: &'q Val) -> Query<'q> {
    match value {
        Val::Text(v) => q.bind(v.as_deref()),
        Val::Int(v) => q.bind(*v),
        Val::Bool(v) => q.bind(*v),
        Val::Time(v) => q.bind(*v),
    }
}

/// Applies `changes` to task `id`, stamping `updated_by` and `updated_at`.
pub async fn update(
    conn: &mut MySqlConnection,
    id: &str,
    changes: &Changes,
    by: &str,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let sets: String = changes.set.iter().map(|(c, _)| format!("{c} = ?, ")).collect::<Vec<_>>().concat();
    let sql = format!("UPDATE task_list SET {sets}updated_by = ?, updated_at = ? WHERE id = ?");
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for (_, value) in &changes.set {
        q = bind(q, value);
    }
    q.bind(by).bind(now).bind(id).execute(conn).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_replaces_and_get_reads() {
        let mut c = Changes::default();
        c.put("karma", Val::Int(Some(1)));
        c.put("event_id", Val::Text(None));
        c.put("karma", Val::Int(Some(2)));
        assert_eq!(c.set.len(), 2);
        assert_eq!(c.get("karma"), Some(&Val::Int(Some(2))));
        assert_eq!(c.event_id(), Some(None));
        assert_eq!(Changes::default().event_id(), None);
    }
}
