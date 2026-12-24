//! `POST`/`DELETE push/devices/` and `POST push/opened/`: the app
//! registers its FCM token, drops it at logout, and reports a tapped push.
//!
//! A token belongs to whoever registered it last, so a phone shared by two
//! accounts only pushes to the one signed in (W2-NTF-23: kept, and each
//! move is logged). Rust adds what Django lacked (W2-NTF-22): only
//! FCM-shaped tokens, [`REGISTER_RATE`] per account, and at most
//! [`MAX_ACTIVE`] active devices per account, the longest unseen dropped.
//! A registration holds the account's row first (ADR 0017), so two at once
//! cannot both stay under the cap, and a suspended or erased account
//! registers nothing (W2-NTF-33).

use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::db::{NO_USER, lock_user};
use platform::envelope::{ApiError, ApiResult, ok};
use platform::form::Body;
use platform::pagination::query_last;
use platform::py;
use platform::sql::{Arg, IDS, query_in};
use platform::throttle::Rate;
use platform::time::{is_zone, now_micros};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::NotifyState;

/// Active devices kept per account.
pub const MAX_ACTIVE: usize = 10;
/// Registrations per account.
pub const REGISTER_RATE: Rate = Rate { limit: 30, period: Duration::from_secs(3600) };
/// `last_seen_at` is rewritten at most this often when nothing else changed.
const SEEN_WRITE_SECS: i64 = 3600;
const PLATFORMS: [&str; 3] = ["android", "ios", "web"];
const TOKEN_REQUIRED: &str = "A device token is required.";

/// An FCM registration token: 32 to 255 characters of `A-Z a-z 0-9 _ - :`.
///
/// ```
/// use notify::push::devices::token_shape_ok;
/// assert!(token_shape_ok(&format!("fK3x:APA91b{}", "Ab-_9".repeat(28))));
/// assert!(!token_shape_ok("short") && !token_shape_ok(&"a b".repeat(20)) && !token_shape_ok(&"a".repeat(256)));
/// ```
pub fn token_shape_ok(token: &str) -> bool {
    (32..=255).contains(&token.len())
        && token.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':'))
}

/// A device registration, checked.
#[derive(Debug, PartialEq, Eq)]
pub struct Registration {
    /// The FCM token.
    pub token: String,
    /// `android`, `ios` or `web`.
    pub platform: String,
    /// The app version, cut to 20 characters.
    pub app_version: Option<String>,
    /// The phone's zone, when it is a real IANA name.
    pub timezone: Option<String>,
}

/// Django's checks of a registration body; a value of the wrong JSON type is
/// a 400, not a 500 (W2-NTF-10).
///
/// # Errors
/// The first bad value's message.
pub fn registration(body: &Body) -> Result<Registration, String> {
    let text = |k: &str| match body.get(k) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(v) if !py::truthy(v) => Ok(String::new()),
        Some(_) => Err(()),
    };
    let token = text("token").map_err(|()| TOKEN_REQUIRED.to_owned())?;
    let token = py::strip(&token);
    if token.is_empty() || token.chars().count() > 255 {
        return Err(TOKEN_REQUIRED.into());
    }
    if !token_shape_ok(token) {
        return Err("This is not a device token.".into());
    }
    let platform = text("platform").unwrap_or_default();
    let platform = py::strip(&platform).to_lowercase();
    if !PLATFORMS.contains(&platform.as_str()) {
        return Err("platform must be one of ['android', 'ios', 'web'].".into());
    }
    let app_version = text("app_version").map_err(|()| "app_version must be text.".to_owned())?;
    let app_version: String = app_version.chars().take(20).collect();
    let timezone = text("timezone").unwrap_or_default();
    let timezone = py::strip(&timezone);
    Ok(Registration {
        token: token.to_owned(),
        platform,
        app_version: (!app_version.is_empty()).then_some(app_version),
        timezone: is_zone(timezone).then(|| timezone.to_owned()),
    })
}

type DeviceRow = (String, String, bool, Option<String>, Option<String>, NaiveDateTime);

async fn by_token(conn: &mut MySqlConnection, token: &str) -> sqlx::Result<Option<DeviceRow>> {
    sqlx::query_as(
        "SELECT id, user_id, is_active, app_version, timezone, last_seen_at FROM user_push_device \
         WHERE token = ? FOR UPDATE",
    )
    .bind(token)
    .fetch_optional(conn)
    .await
}

/// `POST push/devices/`: registers or refreshes the caller's token.
///
/// # Errors
/// Not logged in, a bad body, too many registrations, or the database fails.
pub async fn register(
    State(st): State<NotifyState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let reg = registration(&body).map_err(ApiError::bad)?;
    st.device_registrations.check(user.id())?;
    let now = now_micros();
    let mut tx = st.core.pool.begin().await?;
    if !lock_user(&mut tx, user.id()).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let mut found = by_token(&mut tx, &reg.token).await?;
    if found.is_none() {
        let id = uuid::Uuid::new_v4().to_string();
        let inserted = sqlx::query(
            "INSERT INTO user_push_device (id, user_id, token, platform, app_version, timezone, is_active, \
             failure_count, last_seen_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, 1, 0, ?, ?, ?)",
        )
        .bind(&id)
        .bind(user.id())
        .bind(&reg.token)
        .bind(&reg.platform)
        .bind(&reg.app_version)
        .bind(&reg.timezone)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await;
        match inserted {
            Ok(_) => {}
            // Registered at the same moment by another request: update that row.
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => found = by_token(&mut tx, &reg.token).await?,
            Err(e) => return Err(e.into()),
        }
    }
    let device_id = match found {
        Some(row) => refresh(&mut tx, user.id(), &reg, row, now).await?,
        None => None,
    };
    cap_active(&mut tx, user.id(), device_id.as_deref(), now).await?;
    tx.commit().await?;
    Ok(ok(&json!({"registered": true})))
}

/// Brings an existing row up to date (Django's `changed` dict); its id.
async fn refresh(
    tx: &mut MySqlConnection,
    user_id: &str,
    reg: &Registration,
    (id, owner, active, version, zone, seen): DeviceRow,
    now: NaiveDateTime,
) -> sqlx::Result<Option<String>> {
    let moved = owner != user_id;
    if moved {
        tracing::info!(device = %id, from = %owner, to = %user_id, "push token moved to another account");
    }
    let new_zone = reg.timezone.as_ref().filter(|z| zone.as_ref() != Some(*z));
    let changed = moved || !active || version != reg.app_version || new_zone.is_some();
    if changed || (now - seen).num_seconds() >= SEEN_WRITE_SECS {
        sqlx::query(
            // MySQL assigns left to right: `failure_count` reads the old `is_active`.
            "UPDATE user_push_device SET user_id = ?, failure_count = IF(is_active, failure_count, 0), \
             is_active = 1, app_version = ?, timezone = COALESCE(?, timezone), last_seen_at = ?, updated_at = ? \
             WHERE id = ?",
        )
        .bind(user_id)
        .bind(&reg.app_version)
        .bind(new_zone)
        .bind(now)
        .bind(now)
        .bind(&id)
        .execute(tx)
        .await?;
    }
    Ok(Some(id))
}

/// Deactivates the caller's active devices past [`MAX_ACTIVE`], longest
/// unseen first; `keep` (the one just registered) always stays.
async fn cap_active(
    tx: &mut MySqlConnection,
    user_id: &str,
    keep: Option<&str>,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM user_push_device WHERE user_id = ? AND is_active = 1 \
         ORDER BY id = ? DESC, last_seen_at DESC, created_at DESC, id DESC FOR UPDATE",
    )
    .bind(user_id)
    .bind(keep.unwrap_or_default())
    .fetch_all(&mut *tx)
    .await?;
    let extra = ids.get(MAX_ACTIVE..).unwrap_or_default();
    if extra.is_empty() {
        return Ok(());
    }
    let sql = format!("UPDATE user_push_device SET is_active = 0, updated_at = ? WHERE id IN ({IDS})");
    query_in(&sql, &[Arg::Time(now)], extra).execute(tx).await.map(drop)
}

/// A text field of the body or the query string, stripped (Django's
/// `request.data.get(k) or request.query_params.get(k)`); `None` when absent
/// or not text.
fn field(body: &Body, raw: Option<&str>, key: &str) -> Option<String> {
    let from_body = match body.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(v) if py::truthy(v) => return None,
        _ => None,
    };
    from_body.or_else(|| query_last(raw, key)).map(|s| py::strip(&s).to_owned()).filter(|s| !s.is_empty())
}

/// `DELETE push/devices/`: the caller's token stops receiving pushes.
///
/// # Errors
/// Not logged in, no token, or the database fails.
pub async fn unregister(
    State(st): State<NotifyState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let token = field(&body, raw.as_deref(), "token").ok_or_else(|| ApiError::bad(TOKEN_REQUIRED))?;
    sqlx::query("UPDATE user_push_device SET is_active = 0 WHERE token = ? AND user_id = ?")
        .bind(&token)
        .bind(user.id())
        .execute(&st.core.pool)
        .await?;
    Ok(ok(&json!({"unregistered": true})))
}

/// `POST push/opened/`: marks the caller's push with `dedupe_key` opened.
///
/// # Errors
/// Not logged in, no key, or the database fails.
pub async fn opened(
    State(st): State<NotifyState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let key = field(&body, None, "dedupe_key").ok_or_else(|| ApiError::bad("dedupe_key is required."))?;
    sqlx::query(
        "UPDATE push_delivery_log SET opened_at = ? WHERE user_id = ? AND dedupe_key = ? AND opened_at IS NULL",
    )
    .bind(now_micros())
    .bind(user.id())
    .bind(&key)
    .execute(&st.core.pool)
    .await?;
    Ok(ok(&json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(body: Value) -> Result<Registration, String> {
        let Value::Object(map) = body else { unreachable!("tests pass objects") };
        registration(&Body::from_json(map))
    }

    #[test]
    fn registrations_are_checked_like_django_and_typed() {
        let token = "x".repeat(40);
        let r = reg(json!({"token": format!(" {token} "), "platform": " IOS ", "app_version": "1".repeat(25),
                           "timezone": "Asia/Kolkata"}))
        .unwrap();
        assert_eq!((r.token.as_str(), r.platform.as_str(), r.app_version.unwrap().len()), (token.as_str(), "ios", 20));
        assert_eq!(r.timezone.as_deref(), Some("Asia/Kolkata"));
        let r = reg(json!({"token": token, "platform": "web", "timezone": "Nowhere", "app_version": ""})).unwrap();
        assert_eq!((r.timezone, r.app_version), (None, None));
        for (body, message) in [
            (json!({}), TOKEN_REQUIRED),
            (json!({"token": 5}), TOKEN_REQUIRED),
            (json!({"token": "y".repeat(256)}), TOKEN_REQUIRED),
            (json!({"token": "not a token"}), "This is not a device token."),
            (json!({"token": token}), "platform must be one of ['android', 'ios', 'web']."),
            (json!({"token": token, "platform": "web", "app_version": 7}), "app_version must be text."),
        ] {
            assert_eq!(reg(body.clone()).unwrap_err(), message, "{body}");
        }
    }
}
