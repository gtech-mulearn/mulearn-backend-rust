//! The trail of personal-data exports (W2-USR-27): every CSV download of
//! users writes a `USER_EXPORT` audit row naming who exported what and
//! how many rows, before the file is sent.

use platform::audit::{self, Action, Entry};
use platform::sql::Where;
use serde_json::{Value, json};
use sqlx::MySqlPool;

/// Counts the rows `filter` keeps in `from` (a `FROM ...` clause written in
/// code) and records the export of `route` by `actor`; `detail` holds the
/// filters used, merged with `{"rows": n}`. Answers the row count.
///
/// # Errors
/// A failed query.
pub async fn record(
    pool: &MySqlPool,
    actor: &str,
    (entity_name, route): (&str, &str),
    from: &str,
    filter: &Where,
    detail: Value,
) -> sqlx::Result<i64> {
    let sql = format!("SELECT COUNT(*) {from} WHERE {}", filter.sql());
    let rows: i64 = platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), filter.args().iter().cloned())
        .fetch_one(pool)
        .await?;
    let mut new_data = json!({"rows": rows});
    if let (Some(out), Value::Object(more)) = (new_data.as_object_mut(), detail) {
        out.extend(more);
    }
    let mut conn = pool.acquire().await?;
    let entry = Entry {
        action: Action::UserExport,
        actor_id: actor,
        subject_id: None,
        ig_id: None,
        entity_name,
        entity_id: route,
        old_data: None,
        new_data: Some(new_data),
        remarks: None,
    };
    audit::record(&mut conn, entry).await?;
    Ok(rows)
}
