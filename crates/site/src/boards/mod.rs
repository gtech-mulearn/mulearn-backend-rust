//! Public boards: the top 100 by karma ([`beken`]), the top 100 within some
//! interest groups ([`ig_top`]) and the TOP100 programme board
//! ([`programme`]). Each is built once per cache period, however many
//! requests arrive while it builds (W1-B25), and ties end on the user id
//! (W1-B17).
//!
//! Names on the boards show every user, private or not (ADR 0033). The
//! interest groups shown are the ones a user is in now: Django also listed
//! groups they had left (W1-B42).

pub mod beken;
pub mod ig_top;
pub mod programme;

use platform::sql::fetch_in;
use std::collections::HashMap;

use sqlx::MySqlPool;

/// `(user_id, name)` rows grouped by user, in row order.
async fn names_by_user(pool: &MySqlPool, sql: &str, users: &[String]) -> sqlx::Result<HashMap<String, Vec<String>>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (user, name) in fetch_in::<(String, String), _>(pool, sql, &[], users).await? {
        out.entry(user).or_default().push(name);
    }
    Ok(out)
}

/// Names of the interest groups each user is in, in the order they joined.
async fn current_igs(pool: &MySqlPool, users: &[String]) -> sqlx::Result<HashMap<String, Vec<String>>> {
    names_by_user(
        pool,
        "SELECT l.user_id, ig.name FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
         WHERE l.user_id IN ({ids}) AND l.is_active = 1 ORDER BY l.id",
        users,
    )
    .await
}
