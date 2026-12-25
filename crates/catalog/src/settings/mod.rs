//! Feature settings (`api/dashboard/feature/feature_views.py`): the grit
//! meter flag (`GritMeterToggleAPI`) and the mobile app versions
//! (`AppVersionSettingsAPI`, in [`versions`]), all kept in `system_setting`.
//!
//! | Route (`dashboard/feature/…`) | Methods | Access |
//! |---|---|---|
//! | `grit-meter/` | GET; POST | login; `settings.manage` |
//! | `app-version/` | GET; POST | login; `settings.manage` |
//!
//! - The grit flag is on when it has no row; a save stores exactly `"true"`
//!   or `"false"`.
//! - Saves lock what they read, write with `INSERT … ON DUPLICATE KEY
//!   UPDATE` and commit one audit row per changed value (W4-CAT-8: Django's
//!   `get_or_create` raced into a 500 and nothing recorded who changed a
//!   flag).

pub mod url;
pub mod versions;

use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::Permission;
use serde_json::{Value, json};

use crate::CatalogState;

/// The routes' prefix.
pub const PREFIX: &str = "/api/v1/dashboard/feature";

/// The grit meter flag's key.
pub const GRIT_KEY: &str = "grit_meter_enabled";

/// Django's answer to a body without a JSON boolean `enabled`.
pub const GRIT_INVALID: &str = "Invalid request body. 'enabled' (boolean) is required.";

/// `system_setting` reads and writes shared by the flag and the versions.
mod store {
    use platform::audit::{Action, Entry};
    use platform::sql::{IDS, query_as_in, repeat_row};
    use platform::time::now_micros;
    use serde_json::Value;
    use sqlx::MySqlConnection;

    /// Gives every key a row (`""`, unset) and holds each: `ON DUPLICATE
    /// KEY` takes an existing row's exclusive lock at once, and the rows go
    /// in the order given (callers sort them), so two saves cannot deadlock.
    pub async fn ensure(conn: &mut MySqlConnection, keys: &[String]) -> sqlx::Result<()> {
        let sql = format!(
            "INSERT INTO system_setting (`key`, value, created_at, updated_at) VALUES {} \
             ON DUPLICATE KEY UPDATE `key` = `key`",
            repeat_row("(?, '', ?, ?)", keys.len())
        );
        let now = now_micros();
        let q = keys.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, k| q.bind(k.clone()).bind(now).bind(now));
        q.execute(conn).await.map(drop)
    }

    /// The rows of `keys`, locked until the transaction ends, by key.
    pub async fn lock(conn: &mut MySqlConnection, keys: &[String]) -> sqlx::Result<Vec<(String, String)>> {
        let sql = format!("SELECT `key`, value FROM system_setting WHERE `key` IN ({IDS}) ORDER BY `key` FOR UPDATE");
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        query_as_in(&sql, &[], keys).fetch_all(conn).await
    }

    /// Stores each `(key, value)`, creating a missing row, in one statement.
    pub async fn save(conn: &mut MySqlConnection, pairs: &[(&str, &str)]) -> sqlx::Result<()> {
        if pairs.is_empty() {
            return Ok(());
        }
        let sql = format!(
            "INSERT INTO system_setting (`key`, value, created_at, updated_at) VALUES {} \
             ON DUPLICATE KEY UPDATE value = VALUES(value), updated_at = VALUES(updated_at)",
            repeat_row("(?, ?, ?, ?)", pairs.len())
        );
        let now = now_micros();
        let q = pairs.iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, (k, v)| {
            q.bind((*k).to_owned()).bind((*v).to_owned()).bind(now).bind(now)
        });
        q.execute(conn).await.map(drop)
    }

    /// The audit row of one changed setting.
    pub fn entry<'a>(actor: &'a str, key: &'a str, old: Option<Value>, new: Value) -> Entry<'a> {
        Entry {
            action: Action::SettingUpdate,
            actor_id: actor,
            subject_id: None,
            ig_id: None,
            entity_name: "system_setting",
            entity_id: key,
            old_data: old,
            new_data: Some(new),
            remarks: None,
        }
    }
}

/// Whether a stored grit value means on: no row is on, as in Django;
/// otherwise `"true"` in any case.
///
/// ```
/// use catalog::settings::grit_on;
/// assert!(grit_on(None));
/// assert!(grit_on(Some("TRUE")));
/// assert!(!grit_on(Some("false")));
/// assert!(!grit_on(Some("")));
/// ```
pub fn grit_on(stored: Option<&str>) -> bool {
    stored.is_none_or(|v| v.to_lowercase() == "true")
}

/// The stored spelling of the flag: exactly `"true"` or `"false"`.
///
/// ```
/// assert_eq!(catalog::settings::grit_value(true), "true");
/// assert_eq!(catalog::settings::grit_value(false), "false");
/// ```
pub fn grit_value(on: bool) -> &'static str {
    if on { "true" } else { "false" }
}

/// `GET dashboard/feature/grit-meter/`: `{enabled}`.
async fn grit(State(st): State<CatalogState>, _user: AuthUser) -> ApiResult<Response> {
    let stored: Option<Option<String>> = sqlx::query_scalar("SELECT value FROM system_setting WHERE `key` = ?")
        .bind(GRIT_KEY)
        .fetch_optional(&st.core.pool)
        .await?;
    // A row whose value is NULL reads as off, as Django's `"" == "true"`.
    let on = grit_on(stored.as_ref().map(|value| value.as_deref().unwrap_or("")));
    Ok(envelope::ok(&json!({"enabled": on})))
}

/// `POST dashboard/feature/grit-meter/`: `enabled` must be a JSON boolean.
async fn set_grit(
    State(st): State<CatalogState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::SettingsManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let Some(on) = body.get("enabled").and_then(Value::as_bool) else {
        return Err(ApiError::bad(GRIT_INVALID));
    };
    let value = grit_value(on);
    let mut tx = st.core.pool.begin().await?;
    let old: Option<Option<String>> = sqlx::query_scalar("SELECT value FROM system_setting WHERE `key` = ? FOR UPDATE")
        .bind(GRIT_KEY)
        .fetch_optional(&mut *tx)
        .await?;
    let old = old.map(Option::unwrap_or_default);
    store::save(&mut tx, &[(GRIT_KEY, value)]).await?;
    if old.as_deref() != Some(value) {
        let entry = store::entry(user.id(), GRIT_KEY, old.map(|v| json!({"value": v})), json!({"value": value}));
        platform::audit::record(&mut tx, entry).await?;
    }
    tx.commit().await?;
    let word = if on { "enabled" } else { "disabled" };
    let message = Message::general(format!("Grit Meter system has been successfully {word}."));
    Ok(envelope::ok_with(&message, &json!({"enabled": on})))
}

/// The settings routes.
pub fn router() -> Router<CatalogState> {
    Router::new()
        .route(&format!("{PREFIX}/grit-meter/"), get(grit).post(set_grit))
        .route(&format!("{PREFIX}/app-version/"), get(versions::get).post(versions::save))
}
