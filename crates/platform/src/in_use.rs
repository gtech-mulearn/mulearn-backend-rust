//! Refusing to delete a row other rows still use (ADR 0023): count each use
//! in one query, then name the uses that are not zero.

use sqlx::MySqlConnection;

/// A column that refers to the row: what to call it, and where it is.
#[derive(Debug, Clone, Copy)]
pub struct Use {
    /// The label in the refusal ("tasks").
    pub label: &'static str,
    /// Table.
    pub table: &'static str,
    /// Column holding the row's id.
    pub column: &'static str,
}

/// The count query: one subquery per use, each bound to the row's id.
///
/// ```
/// use platform::in_use::{Use, count_sql};
/// let uses = [Use { label: "tasks", table: "task_list", column: "type_id" }, Use { label: "x", table: "t", column: "c" }];
/// assert_eq!(
///     count_sql(&uses),
///     "SELECT (SELECT COUNT(*) FROM `task_list` WHERE `type_id` = ?), (SELECT COUNT(*) FROM `t` WHERE `c` = ?)"
/// );
/// ```
pub fn count_sql(uses: &[Use]) -> String {
    let parts: Vec<String> =
        uses.iter().map(|u| format!("(SELECT COUNT(*) FROM `{}` WHERE `{}` = ?)", u.table, u.column)).collect();
    format!("SELECT {}", parts.join(", "))
}

/// How many rows of each use refer to `id`, in `uses` order.
///
/// # Errors
/// A failed query.
pub async fn count(conn: &mut MySqlConnection, uses: &[Use], id: &str) -> sqlx::Result<Vec<(&'static str, i64)>> {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(count_sql(uses)));
    for _ in uses {
        q = q.bind(id.to_owned());
    }
    let row = q.fetch_one(conn).await?;
    let mut out = Vec::with_capacity(uses.len());
    for (i, u) in uses.iter().enumerate() {
        out.push((u.label, sqlx::Row::try_get::<i64, _>(&row, i)?));
    }
    Ok(out)
}

/// The refusal for `entity` ("task type") while any count is not zero.
///
/// ```
/// use platform::in_use::refusal;
/// assert_eq!(refusal("task type", &[("tasks", 0)]), None);
/// assert_eq!(
///     refusal("task type", &[("tasks", 2), ("templates", 0), ("rules", 1)]).as_deref(),
///     Some("This task type is in use (tasks: 2, rules: 1) and cannot be deleted.")
/// );
/// ```
pub fn refusal(entity: &str, counts: &[(&str, i64)]) -> Option<String> {
    let used: Vec<String> = counts.iter().filter(|(_, n)| *n > 0).map(|(label, n)| format!("{label}: {n}")).collect();
    (!used.is_empty()).then(|| format!("This {entity} is in use ({}) and cannot be deleted.", used.join(", ")))
}
