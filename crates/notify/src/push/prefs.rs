//! `GET` and `PATCH push/preferences/`: a learner's push switches, muted
//! categories and quiet hours. Without a row the answer is the defaults,
//! with the quiet hours and zone of the global settings.
//!
//! Both answers end with `quiet_hours_enabled`: true when the start and end
//! hours differ, since equal hours mean no quiet hours. The flag has no
//! column; switching it stores the hours (Django PR #3538).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::db::{NO_USER, lock_user};
use platform::envelope::{ApiError, ApiResult, Message, ok, ok_with};
use platform::form::Body;
use platform::time::{is_zone, now_micros};
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::config::defaults::GLOBAL;
use super::config::store;
use crate::NotifyState;

/// At most this many muted categories are kept (Django's `[:20]`).
pub const MAX_MUTED: usize = 20;

/// The switches PATCH checks for a JSON boolean first, in Django's order.
const SWITCHES: [&str; 3] = ["push_enabled", "engagement_enabled", "quiet_hours_enabled"];

type PrefRow = (bool, bool, Option<String>, i16, i16, String);

/// The saved preferences of `user_id`, if any.
async fn saved(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<Map<String, Value>>> {
    let row: Option<PrefRow> = sqlx::query_as(
        "SELECT push_enabled, engagement_enabled, CAST(muted_categories AS CHAR), quiet_start, quiet_end, timezone \
         FROM user_push_preference WHERE user_id = ?",
    )
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|(push, engagement, muted, start, end, zone)| {
        let muted = muted.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null);
        object(json!({"push_enabled": push, "engagement_enabled": engagement, "muted_categories": muted,
                      "quiet_start": start, "quiet_end": end, "timezone": zone}))
    }))
}

/// The global push settings: the code defaults under the stored row.
async fn global(conn: &mut MySqlConnection) -> sqlx::Result<Value> {
    Ok(store::global(&store::load(conn, &["global"], false).await?))
}

/// `_pref_dict(None, g)`: the preferences before the first save, from the
/// global settings `g`.
///
/// ```
/// use notify::push::prefs::defaults;
/// let g = serde_json::json!({"default_quiet_start": 23, "default_quiet_end": 6, "default_timezone": "UTC"});
/// assert_eq!(serde_json::Value::Object(defaults(&g)).to_string(),
///     r#"{"push_enabled":true,"engagement_enabled":true,"muted_categories":[],"quiet_start":23,"quiet_end":6,"timezone":"UTC"}"#);
/// ```
pub fn defaults(g: &Value) -> Map<String, Value> {
    object(json!({"push_enabled": true, "engagement_enabled": true, "muted_categories": [],
                  "quiet_start": g["default_quiet_start"], "quiet_end": g["default_quiet_end"],
                  "timezone": g["default_timezone"]}))
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Whether the stored hours make quiet hours: they differ.
fn quiet_on(prefs: &Map<String, Value>) -> bool {
    prefs.get("quiet_start") != prefs.get("quiet_end")
}

/// `_with_quiet_flag`: `prefs` with `quiet_hours_enabled` last.
///
/// ```
/// use notify::push::prefs::with_quiet_flag;
/// use serde_json::json;
/// let on = with_quiet_flag(json!({"quiet_start": 22, "quiet_end": 8}).as_object().unwrap().clone());
/// assert_eq!(serde_json::Value::Object(on).to_string(), r#"{"quiet_start":22,"quiet_end":8,"quiet_hours_enabled":true}"#);
/// let off = with_quiet_flag(json!({"quiet_start": 9, "quiet_end": 9}).as_object().unwrap().clone());
/// assert_eq!(off["quiet_hours_enabled"], json!(false));
/// ```
pub fn with_quiet_flag(mut prefs: Map<String, Value>) -> Map<String, Value> {
    let on = quiet_on(&prefs);
    prefs.insert("quiet_hours_enabled".into(), Value::Bool(on));
    prefs
}

/// `GET push/preferences/`.
///
/// # Errors
/// Not logged in, or the database fails.
pub async fn get_prefs(State(st): State<NotifyState>, user: AuthUser) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let prefs = match saved(&mut conn, user.id()).await? {
        Some(prefs) => prefs,
        None => defaults(&global(&mut conn).await?),
    };
    Ok(ok(&with_quiet_flag(prefs)))
}

/// A whole hour of the global settings `g`, else of the code defaults
/// (Django's `int(g[key])`, which also took `"21"` and gave 500 for
/// anything else, W2-NTF-41).
fn global_hour(g: &Value, key: &str) -> Value {
    json!(g[key].as_i64().or_else(|| GLOBAL[key].as_i64()))
}

/// The body's changes over `prefs`, with Django's messages and in its
/// order; `g` is the global settings. Only JSON booleans and whole hours
/// pass (`true` is not hour 1, W2-NTF-11); a zone that is not text is
/// refused like a bad one (W2-NTF-10).
///
/// `quiet_hours_enabled` false stores the end hour as the start hour; true
/// when the hours are equal restores the global default hours. Hours sent
/// with it are applied after, and win; true that still leaves equal hours
/// is refused.
///
/// # Errors
/// The first bad value's message.
pub fn apply<'a>(
    prefs: &mut Map<String, Value>,
    g: &Value,
    get: impl Fn(&str) -> Option<&'a Value>,
) -> Result<(), String> {
    if let Some(flag) = SWITCHES.into_iter().find(|f| get(f).is_some_and(|v| !v.is_boolean())) {
        return Err(format!("{flag} must be true or false."));
    }
    for flag in &SWITCHES[..2] {
        if let Some(v) = get(flag) {
            prefs.insert((*flag).into(), v.clone());
        }
    }
    let quiet = get("quiet_hours_enabled").and_then(Value::as_bool);
    if quiet == Some(false) {
        let start = prefs.get("quiet_start").cloned().unwrap_or(Value::Null);
        prefs.insert("quiet_end".into(), start);
    } else if quiet == Some(true) && !quiet_on(prefs) {
        prefs.insert("quiet_start".into(), global_hour(g, "default_quiet_start"));
        prefs.insert("quiet_end".into(), global_hour(g, "default_quiet_end"));
    }
    if let Some(v) = get("muted_categories") {
        let bad = || "muted_categories must be a list of category names.".to_owned();
        let Value::Array(list) = v else { return Err(bad()) };
        let mut names: Vec<&str> = list.iter().map(Value::as_str).collect::<Option<_>>().ok_or_else(bad)?;
        names.sort_unstable();
        names.dedup();
        names.truncate(MAX_MUTED);
        prefs.insert("muted_categories".into(), json!(names));
    }
    for hour in ["quiet_start", "quiet_end"] {
        if let Some(v) = get(hour) {
            match v.as_i64() {
                Some(h) if (0..=23).contains(&h) => prefs.insert(hour.into(), json!(h)),
                _ => return Err(format!("{hour} must be an hour from 0 to 23.")),
            };
        }
    }
    if let Some(v) = get("timezone") {
        if !v.as_str().is_some_and(is_zone) {
            return Err("timezone must be an IANA name like Asia/Kolkata.".into());
        }
        prefs.insert("timezone".into(), v.clone());
    }
    if quiet == Some(true) && !quiet_on(prefs) {
        return Err("Quiet hours need different start and end hours.".into());
    }
    Ok(())
}

/// `PATCH push/preferences/`: saves every field, changed or not
/// (`update_or_create`), and answers with them.
///
/// # Errors
/// Not logged in, a bad value, or the database fails.
pub async fn patch_prefs(
    State(st): State<NotifyState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    // The user's row first (ADR 0017): two saves at once each read the
    // other's changes instead of losing one (W2-NTF-34).
    if !lock_user(&mut tx, user.id()).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let g = global(&mut tx).await?;
    let mut prefs = saved(&mut tx, user.id()).await?.unwrap_or_else(|| defaults(&g));
    apply(&mut prefs, &g, |k| body.get(k)).map_err(ApiError::bad)?;
    sqlx::query(
        "INSERT INTO user_push_preference (user_id, push_enabled, engagement_enabled, muted_categories, quiet_start, \
         quiet_end, timezone, updated_at) VALUES (?, ?, ?, CAST(? AS JSON), ?, ?, ?, ?) ON DUPLICATE KEY UPDATE \
         push_enabled = VALUES(push_enabled), engagement_enabled = VALUES(engagement_enabled), \
         muted_categories = VALUES(muted_categories), quiet_start = VALUES(quiet_start), \
         quiet_end = VALUES(quiet_end), timezone = VALUES(timezone), updated_at = VALUES(updated_at)",
    )
    .bind(user.id())
    .bind(prefs["push_enabled"].as_bool())
    .bind(prefs["engagement_enabled"].as_bool())
    .bind(prefs["muted_categories"].to_string())
    .bind(prefs["quiet_start"].as_i64())
    .bind(prefs["quiet_end"].as_i64())
    .bind(prefs["timezone"].as_str())
    .bind(now_micros())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Notification settings saved."), &with_quiet_flag(prefs)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(body: &Value) -> Result<Map<String, Value>, String> {
        run_from(22, 8, body)
    }

    /// `body` over saved hours `start`-`end`, with global defaults 21-7.
    fn run_from(start: i64, end: i64, body: &Value) -> Result<Map<String, Value>, String> {
        let mut prefs = json!({"push_enabled": true, "engagement_enabled": true, "muted_categories": [],
                               "quiet_start": start, "quiet_end": end, "timezone": "Asia/Kolkata"})
        .as_object()
        .cloned()
        .unwrap();
        let g = json!({"default_quiet_start": 21, "default_quiet_end": 7});
        apply(&mut prefs, &g, |k| body.get(k)).map(|()| prefs)
    }

    fn hours(p: &Map<String, Value>) -> (i64, i64) {
        (p["quiet_start"].as_i64().unwrap(), p["quiet_end"].as_i64().unwrap())
    }

    #[test]
    fn the_quiet_switch_stores_hours_and_sent_hours_win() {
        let off = run(&json!({"quiet_hours_enabled": false})).unwrap();
        assert_eq!(hours(&off), (22, 22), "off keeps the start hour");
        assert!(!with_quiet_flag(off).get("quiet_hours_enabled").unwrap().as_bool().unwrap());
        assert_eq!(hours(&run_from(5, 5, &json!({"quiet_hours_enabled": true})).unwrap()), (21, 7), "the defaults");
        assert_eq!(hours(&run(&json!({"quiet_hours_enabled": true})).unwrap()), (22, 8), "different hours stay");
        let sent = run_from(5, 5, &json!({"quiet_hours_enabled": true, "quiet_start": 1, "quiet_end": 4})).unwrap();
        assert_eq!(hours(&sent), (1, 4));
        let late = run(&json!({"quiet_hours_enabled": false, "quiet_end": 3})).unwrap();
        assert_eq!(hours(&late), (22, 3), "an hour sent with off still wins");
        assert_eq!(hours(&run_from(5, 5, &json!({"quiet_start": 6})).unwrap()), (6, 5), "no switch: no change");
        let equal = json!({"quiet_hours_enabled": true, "quiet_start": 4, "quiet_end": 4});
        assert_eq!(run(&equal).unwrap_err(), "Quiet hours need different start and end hours.");
        let (on, mut p) = (json!({"quiet_hours_enabled": true}), run_from(5, 5, &json!({})).unwrap());
        apply(&mut p, &json!({"default_quiet_start": "x"}), |k| on.get(k)).unwrap();
        assert_eq!(hours(&p), (22, 8), "a bad or missing stored default falls back to the code's");
    }

    #[test]
    fn switches_are_checked_before_anything_else() {
        for (body, message) in [
            (json!({"quiet_hours_enabled": "no", "push_enabled": 1}), "push_enabled must be true or false."),
            (json!({"quiet_hours_enabled": null}), "quiet_hours_enabled must be true or false."),
            (json!({"quiet_hours_enabled": 1, "muted_categories": 1}), "quiet_hours_enabled must be true or false."),
            (json!({"engagement_enabled": "true", "quiet_end": 99}), "engagement_enabled must be true or false."),
        ] {
            assert_eq!(run(&body).unwrap_err(), message, "{body}");
        }
    }

    #[test]
    fn values_are_typed_and_muted_names_sorted_once() {
        let p = run(&json!({"push_enabled": false, "muted_categories": ["b", "a", "b"], "quiet_start": 0,
                            "timezone": "UTC"}))
        .unwrap();
        assert_eq!(
            Value::Object(p).to_string(),
            r#"{"push_enabled":false,"engagement_enabled":true,"muted_categories":["a","b"],"quiet_start":0,"quiet_end":8,"timezone":"UTC"}"#
        );
        let many: Vec<String> = (0..30).map(|i| format!("c{i:02}")).collect();
        assert_eq!(run(&json!({"muted_categories": many})).unwrap()["muted_categories"].as_array().unwrap().len(), 20);
        for (body, message) in [
            (json!({"push_enabled": "false"}), "push_enabled must be true or false."),
            (json!({"muted_categories": "a"}), "muted_categories must be a list of category names."),
            (json!({"muted_categories": [1]}), "muted_categories must be a list of category names."),
            (json!({"quiet_start": true}), "quiet_start must be an hour from 0 to 23."),
            (json!({"quiet_end": 24}), "quiet_end must be an hour from 0 to 23."),
            (json!({"quiet_end": 2.0}), "quiet_end must be an hour from 0 to 23."),
            (json!({"timezone": 5}), "timezone must be an IANA name like Asia/Kolkata."),
            (json!({"timezone": ""}), "timezone must be an IANA name like Asia/Kolkata."),
        ] {
            assert_eq!(run(&body).unwrap_err(), message, "{body}");
        }
    }
}
