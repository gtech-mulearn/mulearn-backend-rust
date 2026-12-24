//! `GET` and `PATCH push/preferences/`: a learner's push switches, muted
//! categories and quiet hours. Without a row the answer is the defaults,
//! with the quiet hours and zone of the global settings.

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

use super::config::store;
use crate::NotifyState;

/// At most this many muted categories are kept (Django's `[:20]`).
pub const MAX_MUTED: usize = 20;

type PrefRow = (bool, bool, Option<String>, i16, i16, String);

/// The saved preferences of `user_id`, or the defaults (`_pref_dict`).
async fn current(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Map<String, Value>> {
    let row: Option<PrefRow> = sqlx::query_as(
        "SELECT push_enabled, engagement_enabled, CAST(muted_categories AS CHAR), quiet_start, quiet_end, timezone \
         FROM user_push_preference WHERE user_id = ?",
    )
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;
    let value = if let Some((push, engagement, muted, start, end, zone)) = row {
        let muted = muted.and_then(|m| serde_json::from_str(&m).ok()).unwrap_or(Value::Null);
        json!({"push_enabled": push, "engagement_enabled": engagement, "muted_categories": muted,
               "quiet_start": start, "quiet_end": end, "timezone": zone})
    } else {
        let g = store::global(&store::load(conn, &["global"], false).await?);
        json!({"push_enabled": true, "engagement_enabled": true, "muted_categories": [],
               "quiet_start": g["default_quiet_start"], "quiet_end": g["default_quiet_end"],
               "timezone": g["default_timezone"]})
    };
    Ok(match value {
        Value::Object(m) => m,
        _ => Map::new(),
    })
}

/// `GET push/preferences/`.
///
/// # Errors
/// Not logged in, or the database fails.
pub async fn get_prefs(State(st): State<NotifyState>, user: AuthUser) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    Ok(ok(&current(&mut conn, user.id()).await?))
}

/// The body's changes over `prefs`, with Django's messages. Only JSON
/// booleans and whole hours pass (`true` is not hour 1, W2-NTF-11); a zone
/// that is not text is refused like a bad one (W2-NTF-10).
///
/// # Errors
/// The first bad value's message.
pub fn apply<'a>(prefs: &mut Map<String, Value>, get: impl Fn(&str) -> Option<&'a Value>) -> Result<(), String> {
    for flag in ["push_enabled", "engagement_enabled"] {
        if let Some(v) = get(flag) {
            if !v.is_boolean() {
                return Err(format!("{flag} must be true or false."));
            }
            prefs.insert(flag.into(), v.clone());
        }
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
    let mut prefs = current(&mut tx, user.id()).await?;
    apply(&mut prefs, |k| body.get(k)).map_err(ApiError::bad)?;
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
    Ok(ok_with(&Message::general("Notification settings saved."), &prefs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(body: &Value) -> Result<Map<String, Value>, String> {
        let mut prefs = json!({"push_enabled": true, "engagement_enabled": true, "muted_categories": [],
                               "quiet_start": 22, "quiet_end": 8, "timezone": "Asia/Kolkata"})
        .as_object()
        .cloned()
        .unwrap();
        apply(&mut prefs, |k| body.get(k)).map(|()| prefs)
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
