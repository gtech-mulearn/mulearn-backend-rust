//! The id-list SQL helpers of [`super::Cast`]'s set-up and clean-up.

use sqlx::MySqlPool;

/// Runs `sql` over `ids` ([`platform::sql::query_in`]), again after a
/// deadlock: parallel tests' cleanups lock neighbouring index ranges.
pub(super) async fn delete_in(pool: &MySqlPool, sql: &str, ids: &[impl AsRef<str>]) {
    if ids.is_empty() {
        return;
    }
    for attempt in 1.. {
        match platform::sql::query_in(sql, &[], ids).execute(pool).await {
            Ok(_) => return,
            Err(e)
                if attempt < 5
                    && e.as_database_error().and_then(sqlx::error::DatabaseError::code).as_deref() == Some("40001") =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(50 * attempt)).await;
            }
            Err(e) => panic!("{sql}: {e}"),
        }
    }
}

/// The ids `sql` (one `{ids}` list) selects.
pub(super) async fn ids_in(pool: &MySqlPool, sql: &str, ids: &[impl AsRef<str>]) -> Vec<String> {
    let rows: Vec<(String,)> = platform::sql::fetch_in(pool, sql, &[], ids).await.unwrap();
    rows.into_iter().map(|(id,)| id).collect()
}
