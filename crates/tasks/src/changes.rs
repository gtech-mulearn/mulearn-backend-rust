//! Column writes on `task_list`: validated values and the one `UPDATE`
//! that applies them.

use chrono::NaiveDateTime;
use platform::time::whole_second;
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

    /// The columns a new task writes, at the model's defaults.
    pub fn defaults() -> Self {
        let null = || Val::Text(None);
        let set = vec![
            ("hashtag", null()),
            ("discord_link", null()),
            ("title", null()),
            ("description", null()),
            ("karma", Val::Int(None)),
            ("channel_id", null()),
            ("type_id", null()),
            ("active", Val::Bool(true)),
            ("variable_karma", Val::Bool(false)),
            ("usage_count", Val::Int(Some(1))),
            ("level_id", null()),
            ("org_id", null()),
            ("ig_id", null()),
            ("event", null()),
            ("bonus_karma", Val::Int(None)),
            ("bonus_time", Val::Time(None)),
            ("event_id", null()),
            ("approval_status", Val::Text(Some("approved".into()))),
        ];
        Self { set }
    }

    /// Sets every column of `other`.
    pub fn apply(&mut self, other: Self) {
        for (column, value) in other.set {
            self.put(column, value);
        }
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

/// Inserts task `id` with `columns`, live, written by `by` at `now`.
pub async fn insert(
    conn: &mut MySqlConnection,
    id: &str,
    columns: &Changes,
    by: &str,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let names: Vec<&str> = columns.set.iter().map(|(c, _)| *c).collect();
    let sql = format!(
        "INSERT INTO task_list (id, {}, is_deleted, created_by, updated_by, created_at, updated_at)
         VALUES (?, {}, 0, ?, ?, ?, ?)",
        names.join(", "),
        platform::sql::marks(names.len())
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(id);
    for (_, value) in &columns.set {
        q = bind(q, value);
    }
    q.bind(by).bind(by).bind(now).bind(now).execute(conn).await.map(drop)
}

/// Soft-deletes task `id`: deleted and inactive, by `by` at `now`. Both
/// Django views took `deleted_at` from `get_current_utc_time`, to the second.
pub async fn soft_delete(conn: &mut MySqlConnection, id: &str, by: &str, now: NaiveDateTime) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE task_list SET is_deleted = 1, active = 0, deleted_at = ?, deleted_by = ?, updated_by = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(whole_second(now))
    .bind(by)
    .bind(by)
    .bind(now)
    .bind(id)
    .execute(conn)
    .await
    .map(drop)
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

    #[test]
    fn defaults_take_overrides() {
        let mut c = Changes::defaults();
        assert_eq!(c.get("approval_status"), Some(&Val::Text(Some("approved".into()))));
        assert_eq!(c.get("usage_count"), Some(&Val::Int(Some(1))));
        let mut given = Changes::default();
        given.put("active", Val::Bool(false));
        given.put("requested_by", Val::Text(Some("u".into())));
        let n = c.set.len();
        let mut names: Vec<&str> = c.set.iter().map(|(c, _)| *c).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), n, "each column once");
        assert_eq!(c.get("bonus_karma"), Some(&Val::Int(None)));
        assert_eq!(c.get("active"), Some(&Val::Bool(true)));
        c.apply(given);
        assert_eq!(c.set.len(), n + 1);
        assert_eq!(c.get("active"), Some(&Val::Bool(false)));
        assert_eq!(c.get("requested_by"), Some(&Val::Text(Some("u".into()))));
    }
}
