//! The admin location pages (`dashboard/location/{level}/`): access, the
//! lists against SQL written per level, writes at every level, DRF's field
//! errors, deletes refused while in use (ADR 0023) and racing an insert, the
//! referring columns against the schema, and the pairs that answer 405.
//!
//! The seed's one Admin calls the routes, so no test writes role links.
//! Rows a test writes are named with that test's mark, and each test first
//! removes what a failed run of it left. This file holds the fixtures the
//! three test files share.

mod races;
mod reads;
mod writes;

use axum::http::StatusCode;
use catalog::locations::Level;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{Fixture, Res, pick};

const L: &str = "dashboard/location";

const ACTIVE: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL";
const SEED_ADMIN: &str = "EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
    WHERE rl.user_id = u.id AND r.title = 'Admins' AND rl.verified = 1 AND rl.is_active = 1
      AND rl.created_by <> rl.user_id)";

/// The seed's Admin.
async fn admin(pool: &MySqlPool) -> Fixture {
    pick(pool, &format!("{ACTIVE} AND {SEED_ADMIN}"), 0).await
}

/// An active user who is no Admin.
async fn someone(pool: &MySqlPool) -> Fixture {
    pick(pool, &format!("{ACTIVE} AND NOT {SEED_ADMIN}"), 0).await
}

/// Removes the locations named with `mark`, lowest level first, but only
/// rows nothing refers to: a plain delete would cascade (ADR 0023) into
/// rows another test may have pointed at one of them.
async fn cleanup(pool: &MySqlPool, mark: &str) {
    for level in Level::ALL.into_iter().rev() {
        let unused: Vec<String> = level
            .references()
            .iter()
            .map(|r| format!("NOT EXISTS (SELECT 1 FROM `{}` r WHERE r.`{}` = t.id)", r.table, r.column))
            .collect();
        let sql = format!(
            "DELETE t FROM `{}` t WHERE t.name LIKE CONCAT(?, '%') AND {}",
            level.table(),
            unused.join(" AND ")
        );
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(mark).execute(pool).await.unwrap();
    }
}

/// `column` of the first seeded row of `level` (by id) matching `filter` on
/// `t`: never a row a test wrote, which that test may delete meanwhile.
async fn seeded(pool: &MySqlPool, column: &str, level: Level, filter: &str) -> String {
    let sql = format!(
        "SELECT t.{column} FROM `{}` t WHERE t.name NOT LIKE 'w1-%' AND {filter} ORDER BY t.id LIMIT 1",
        level.table()
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap()
}

async fn id_named(pool: &MySqlPool, level: Level, name: &str) -> String {
    let sql = format!("SELECT id FROM `{}` WHERE name = ?", level.table());
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(name).fetch_one(pool).await.unwrap()
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

/// A failed write: `general` holds DRF's field errors.
#[track_caller]
fn fields(res: &Res, want: &Value) {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(res.json["message"]["general"], json!([want]));
}
