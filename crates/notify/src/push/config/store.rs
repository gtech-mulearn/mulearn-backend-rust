//! The stored push settings: one `push_config` row per section (`global`,
//! `rule:<KEY>`, `types`), each overriding the code defaults key by key.
//!
//! Django keeps the merged settings in its cache for 60 seconds under
//! [`CACHE_KEY`], pickled. Rust reads the rows themselves (a handful of
//! small rows) and deletes Django's copy after a change commits, so the
//! Python workers read the change at once.

use platform::py;
use platform::sql::{IDS, fetch_in};
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::defaults::{GLOBAL, PUSH_TYPES, RULES, TYPES_OFF, limits};

/// Django's cache key for the merged settings.
pub const CACHE_KEY: &str = "push:config:v1";

/// Stored sections by key.
pub type Rows = Map<String, Value>;

/// `rows` of `keys` (every row when `keys` is empty), locked when `lock`.
///
/// # Errors
/// The query fails, or a stored value is not JSON.
pub async fn load(conn: &mut MySqlConnection, keys: &[&str], lock: bool) -> sqlx::Result<Rows> {
    let lock = if lock { " FOR UPDATE" } else { "" };
    let base = "SELECT `key`, CAST(value AS CHAR) FROM push_config";
    let rows: Vec<(String, String)> = if keys.is_empty() {
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{base}{lock}"))).fetch_all(conn).await?
    } else {
        fetch_in(conn, &format!("{base} WHERE `key` IN ({IDS}){lock}"), &[], keys).await?
    };
    rows.into_iter()
        .map(|(k, v)| serde_json::from_str(&v).map(|v| (k, v)).map_err(|e| sqlx::Error::Decode(e.into())))
        .collect()
}

/// `_merge`: `over`'s keys over `base`'s, objects merged key by key.
///
/// ```
/// use notify::push::config::store::merge;
/// use serde_json::json;
/// let m = merge(&json!({"a": 1, "b": {"c": 1, "d": 2}}), &json!({"b": {"d": 3}, "e": 4}));
/// assert_eq!(m.to_string(), r#"{"a":1,"b":{"c":1,"d":3},"e":4}"#);
/// ```
pub fn merge(base: &Value, over: &Value) -> Value {
    let mut out = base.clone();
    if let (Value::Object(out_map), Value::Object(over)) = (&mut out, over) {
        for (k, v) in over {
            let merged = match out_map.get(k) {
                Some(b @ Value::Object(_)) if v.is_object() => merge(b, v),
                _ => v.clone(),
            };
            out_map.insert(k.clone(), merged);
        }
    }
    out
}

fn stored<'a>(rows: &'a Rows, key: &str) -> &'a Value {
    static EMPTY: Value = Value::Null;
    rows.get(key).unwrap_or(&EMPTY)
}

/// The global settings: the defaults under the stored `global` row.
pub fn global(rows: &Rows) -> Value {
    merge(&GLOBAL, stored(rows, "global"))
}

/// Whether pushes of the type `notif_type` are on (`push_allowed_for_type`
/// past its eligibility check): the stored `types` switch when it is set,
/// else on unless the type is off by default.
///
/// ```
/// use notify::push::config::store::{Rows, type_on};
/// use serde_json::json;
/// let rows: Rows = serde_json::from_value(json!({"types": {"LC_INVITE": 0, "EVENT_PUBLISHED": true}})).unwrap();
/// assert!(!type_on(&rows, "LC_INVITE") && type_on(&rows, "EVENT_PUBLISHED"));
/// assert!(type_on(&rows, "LC_JOIN_APPROVED") && !type_on(&Rows::new(), "EVENT_PUBLISHED"));
/// ```
pub fn type_on(rows: &Rows, notif_type: &str) -> bool {
    match stored(rows, "types").get(notif_type) {
        Some(v) if !v.is_null() => py::truthy(v),
        _ => !TYPES_OFF.contains(&notif_type),
    }
}

/// The `admin/config/` answer (`AdminConfigAPI.get`): whether FCM is set
/// up, the merged settings, each push-eligible type's switch, and the range
/// PATCH accepts for each whole-number global setting (`limits`, Django PR
/// #3538).
pub fn answer(rows: &Rows, configured: bool) -> Value {
    let rules: Map<String, Value> = RULES
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, default)| (key.clone(), merge(default, stored(rows, &format!("rule:{key}")))))
        .collect();
    let types: Map<String, Value> =
        PUSH_TYPES.iter().map(|t| ((*t).to_owned(), Value::Bool(type_on(rows, t)))).collect();
    json!({"configured": configured, "global": global(rows), "rules": rules, "types": types, "limits": limits()})
}

/// Gives every section of `keys` a row, empty when it had none, and holds
/// each: under READ COMMITTED a lock on a missing row holds nothing, and two
/// first saves of one section each started from empty, the later dropping
/// the other's keys (W2-NTF-37). `ON DUPLICATE KEY` takes an existing row's
/// exclusive lock at once (`INSERT IGNORE` took a shared one, and two saves
/// holding it deadlocked on the upgrade); rows go in sorted order.
///
/// # Errors
/// The write fails.
pub async fn ensure(conn: &mut MySqlConnection, keys: &[&str], user_id: &str) -> sqlx::Result<()> {
    let mut sorted = keys.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.is_empty() {
        return Ok(());
    }
    let rows = platform::sql::repeat_row("(?, CAST('{}' AS JSON), ?, ?)", sorted.len());
    let sql = format!(
        "INSERT INTO push_config (`key`, value, updated_by, updated_at) VALUES {rows} ON DUPLICATE KEY UPDATE `key` = `key`"
    );
    let now = platform::time::now_micros();
    let q = sorted
        .iter()
        .fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, key| q.bind(*key).bind(user_id.to_owned()).bind(now));
    q.execute(conn).await.map(drop)
}

/// Deletes the row of one section.
///
/// # Errors
/// The write fails.
pub async fn forget(conn: &mut MySqlConnection, key: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM push_config WHERE `key` = ?").bind(key).execute(conn).await.map(drop)
}

/// `update_or_create` of one section by `user_id`.
///
/// # Errors
/// The write fails.
pub async fn save(conn: &mut MySqlConnection, key: &str, value: &Value, user_id: &str) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO push_config (`key`, value, updated_by, updated_at) VALUES (?, CAST(? AS JSON), ?, ?) \
         ON DUPLICATE KEY UPDATE value = VALUES(value), updated_by = VALUES(updated_by), updated_at = VALUES(updated_at)",
    )
    .bind(key)
    .bind(value.to_string())
    .bind(user_id)
    .bind(platform::time::now_micros())
    .execute(conn)
    .await
    .map(drop)
}
