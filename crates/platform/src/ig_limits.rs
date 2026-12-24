//! Django's `utils/ig_limits.py`: how many learner interest groups a user
//! may hold, which depends on their level.

use sqlx::MySqlPool;

/// How many learner interest groups a user at `level_order` may pick:
/// 3, or 6 from level 5.
///
/// ```
/// use platform::ig_limits::max_interest_groups;
/// assert_eq!(max_interest_groups(None), 3);
/// assert_eq!(max_interest_groups(Some(4)), 3);
/// assert_eq!(max_interest_groups(Some(5)), 6);
/// ```
pub fn max_interest_groups(level_order: Option<i32>) -> u8 {
    if level_order.is_some_and(|o| o >= 5) { 6 } else { 3 }
}

/// Level order of the user's level, if any.
///
/// # Errors
/// A failed query.
pub async fn level_order(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Option<i32>> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT lv.level_order FROM user_lvl_link l JOIN level lv ON lv.id = l.level_id
         WHERE l.user_id = ? ORDER BY l.id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(o,)| o))
}

/// [`max_interest_groups`] for `user_id`'s current level.
///
/// # Errors
/// A failed query.
pub async fn for_user(pool: &MySqlPool, user_id: &str) -> sqlx::Result<u8> {
    Ok(max_interest_groups(level_order(pool, user_id).await?))
}
