//! The mobile app's version settings (`api/mobile_app/versions.py`), read
//! and saved through `feature/app-version/` (`AppVersionSettingsAPI`) and
//! read publicly by `site::appver`.
//!
//! Six `system_setting` rows, `app_<platform>_<field>`; an unset value, or
//! a missing row, is `""`. A save checks the body without a lock, then
//! gives every key a row, locks the six in key order, checks again against
//! what they hold, writes only the values that changed with one audit row
//! each, and after the commit drops Django's `app:version:generation`
//! cache key, so Django's cached public answer moves on as its own save
//! makes it (Django sets a new generation; a missing one is minted on the
//! next read, the same effect). Rust's public read is not cached.

use std::collections::HashMap;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::Entry;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::permission::Permission;
use platform::py::strip;
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use super::store;
use crate::CatalogState;

/// Platforms, in Django's `PLATFORMS` order.
pub const PLATFORMS: [&str; 2] = ["android", "ios"];
/// Fields per platform, in Django's `FIELDS` order.
pub const FIELDS: [&str; 3] = ["min_version", "latest_version", "store_url"];
/// The fields that hold a version.
const VERSION_FIELDS: [&str; 2] = ["min_version", "latest_version"];
/// Django's cache key naming the current generation of its cached answer.
pub const GENERATION: &str = "app:version:generation";
/// `system_setting.value` is `varchar(100)`.
const MAX_VALUE_LENGTH: usize = 100;

/// A setting's key, `app_<platform>_<field>`.
///
/// ```
/// assert_eq!(catalog::settings::versions::key("ios", "store_url"), "app_ios_store_url");
/// ```
pub fn key(platform: &str, field: &str) -> String {
    format!("app_{platform}_{field}")
}

/// The six keys, sorted (the order their rows are locked in).
pub fn keys() -> Vec<String> {
    let mut all: Vec<String> = PLATFORMS.iter().flat_map(|p| FIELDS.iter().map(move |f| key(p, f))).collect();
    all.sort_unstable();
    all
}

/// `{"android": {...}, "ios": {...}}` from the stored rows. Keys match
/// exactly: the collation would also return `APP_ANDROID_MIN_VERSION`.
///
/// ```
/// let v = catalog::settings::versions::shape(&[("app_ios_store_url".into(), "https://x".into()), ("APP_IOS_MIN_VERSION".into(), "9.9.9".into())]);
/// assert_eq!(v["ios"]["store_url"], "https://x");
/// assert_eq!(v["ios"]["min_version"], "");
/// assert_eq!(v["android"]["latest_version"], "");
/// ```
pub fn shape(rows: &[(String, String)]) -> Value {
    let stored: HashMap<&str, &str> = rows.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut out = Map::new();
    for platform in PLATFORMS {
        let mut fields = Map::new();
        for field in FIELDS {
            let value = stored.get(key(platform, field).as_str()).copied().unwrap_or("");
            fields.insert(field.to_owned(), Value::from(value));
        }
        out.insert(platform.to_owned(), Value::Object(fields));
    }
    Value::Object(out)
}

/// The stored settings, uncached.
///
/// # Errors
/// A database error.
pub async fn read(pool: &MySqlPool) -> sqlx::Result<Value> {
    let rows: Vec<(String, String)> =
        platform::sql::fetch_in(pool, "SELECT `key`, value FROM system_setting WHERE `key` IN ({ids})", &[], &keys())
            .await?;
    Ok(shape(&rows))
}

/// `(major, minor, patch)` of `MAJOR.MINOR.PATCH`, each 1 to 9 ASCII
/// digits, else `None`.
///
/// ```
/// use catalog::settings::versions::parse_version;
/// assert_eq!(parse_version("1.10.0"), Some((1, 10, 0)));
/// assert_eq!(parse_version("v1.0.0"), None);
/// assert_eq!(parse_version("1.0"), None);
/// assert_eq!(parse_version("1.0.1234567890"), None);
/// ```
pub fn parse_version(value: &str) -> Option<(u32, u32, u32)> {
    let parts: Vec<&str> = value.split('.').collect();
    let [a, b, c] = parts.as_slice() else { return None };
    let num = |p: &str| {
        ((1..=9).contains(&p.len()) && p.bytes().all(|d| d.is_ascii_digit())).then(|| p.parse().ok()).flatten()
    };
    Some((num(a)?, num(b)?, num(c)?))
}

/// What a store link is missing, or `None`.
fn store_url_error(value: &str) -> Option<String> {
    if value.chars().count() > MAX_VALUE_LENGTH {
        return Some(format!("must be at most {MAX_VALUE_LENGTH} characters"));
    }
    (!super::url::valid(value)).then(|| "must be a link starting with https:// or http://".to_owned())
}

/// One value a save changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The setting's key.
    pub key: String,
    /// The stored value.
    pub old: String,
    /// The value to store.
    pub new: String,
}

/// What a body asks for: the changed values and its errors.
#[derive(Debug, Default, PartialEq)]
pub struct Checked {
    /// The values that differ from the stored ones, in platform then field
    /// order.
    pub changes: Vec<Change>,
    /// Readable error sentences; empty when the body is valid.
    pub general: Vec<String>,
    /// The same errors as `{platform: {field: [error]}}`.
    pub fields: Map<String, Value>,
}

impl Checked {
    fn fail(&mut self, at: Option<(&str, &str)>, text: String) {
        if let Some((platform, field)) = at
            && let Value::Object(by_field) = self.fields.entry(platform).or_insert_with(|| json!({}))
            && let Value::Array(list) = by_field.entry(field).or_insert_with(|| json!([]))
        {
            list.push(Value::String(text.clone()));
        }
        self.general.push(text);
    }

    /// Django's failure: the sentences as the general message, the field
    /// errors beside it.
    pub fn into_error(self) -> ApiError {
        let general = self.general.into_iter().map(Value::String).collect();
        ApiError::BadRequest {
            message: Box::new(Message { general, extra: self.fields }),
            response: Box::new(json!({})),
        }
    }
}

/// Django's `validate_update`: `data` against `current` (a [`shape`]).
/// Either platform, and any field of one, may be left out; `""` or null
/// unsets a field; values are trimmed.
pub fn validate(data: Option<&Map<String, Value>>, current: &Value) -> Checked {
    let mut out = Checked::default();
    let Some(data) = data.filter(|d| !d.is_empty()) else {
        out.fail(None, r#"Send the settings to change, e.g. {"android": {"latest_version": "1.4.0"}}."#.to_owned());
        return out;
    };
    let unknown: Vec<&str> = data.keys().map(String::as_str).filter(|k| !PLATFORMS.contains(k)).collect();
    if !unknown.is_empty() {
        out.fail(None, format!("Unknown platform: {}. Use android or ios.", unknown.join(", ")));
    }
    for platform in PLATFORMS {
        let Some(sent) = data.get(platform) else { continue };
        let name = if platform == "ios" { "iOS" } else { "Android" };
        let Some(sent) = sent.as_object() else {
            out.fail(None, format!("{name} settings must be an object."));
            continue;
        };
        let unknown: Vec<&str> = sent.keys().map(String::as_str).filter(|k| !FIELDS.contains(k)).collect();
        if !unknown.is_empty() {
            out.fail(None, format!("Unknown {name} field: {}. Use {}.", unknown.join(", "), FIELDS.join(", ")));
        }
        let stored = |field: &str| current[platform][field].as_str().unwrap_or("").to_owned();
        let mut merged: HashMap<&str, String> = FIELDS.iter().map(|f| (*f, stored(f))).collect();
        for field in FIELDS {
            let Some(value) = sent.get(field) else { continue };
            let label = format!("{name} {}", field_name(field));
            let value = match value {
                Value::Null => String::new(),
                Value::String(s) => strip(s).to_owned(),
                _ => {
                    out.fail(Some((platform, field)), format!("{label} must be text."));
                    continue;
                }
            };
            if !value.is_empty() && VERSION_FIELDS.contains(&field) && parse_version(&value).is_none() {
                out.fail(Some((platform, field)), format!("{label} must be MAJOR.MINOR.PATCH, like 1.4.0."));
                continue;
            }
            if !value.is_empty()
                && field == "store_url"
                && let Some(problem) = store_url_error(&value)
            {
                out.fail(Some((platform, field)), format!("{label} {problem}."));
                continue;
            }
            if value != stored(field) {
                out.changes.push(Change { key: key(platform, field), old: stored(field), new: value.clone() });
            }
            merged.insert(field, value);
        }
        let failed = out.fields.get(platform).and_then(Value::as_object);
        if !VERSION_FIELDS.iter().any(|f| failed.is_some_and(|m| m.contains_key(*f))) {
            let (min, latest) = (&merged["min_version"], &merged["latest_version"]);
            if let (Some(lo), Some(hi)) = (parse_version(min), parse_version(latest))
                && lo > hi
            {
                let text = format!("{name} minimum version ({min}) can't be above the latest version ({latest}).");
                out.fail(Some((platform, "min_version")), text);
            }
        }
    }
    out
}

/// A field's words in the error sentences.
fn field_name(field: &str) -> &'static str {
    match field {
        "min_version" => "minimum version",
        "latest_version" => "latest version",
        _ => "store link",
    }
}

/// `current` with `changes` applied.
fn applied(current: &Value, changes: &[Change]) -> Value {
    let mut next = current.clone();
    for platform in PLATFORMS {
        for field in FIELDS {
            if let Some(change) = changes.iter().find(|c| c.key == key(platform, field)) {
                next[platform][field] = Value::from(change.new.as_str());
            }
        }
    }
    next
}

/// `GET dashboard/feature/app-version/`.
pub async fn get(State(st): State<CatalogState>, _user: AuthUser) -> ApiResult<Response> {
    Ok(envelope::ok(&read(&st.core.pool).await?))
}

/// The body as a JSON object, `None` when it is not one.
fn object(body: &Body) -> Option<Map<String, Value>> {
    if body.shape_errors().is_some() {
        return None;
    }
    Some(body.keys().filter_map(|k| body.get(k).map(|v| (k.to_owned(), v.clone()))).collect())
}

/// `POST dashboard/feature/app-version/`: "Mobile app versions saved." with
/// the saved settings.
pub async fn save(
    State(st): State<CatalogState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::SettingsManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let data = object(&body);
    // Shape and format errors need no lock.
    let first = validate(data.as_ref(), &read(&st.core.pool).await?);
    if !first.general.is_empty() {
        return Err(first.into_error());
    }
    let keys = keys();
    let mut tx = st.core.pool.begin().await?;
    store::ensure(&mut tx, &keys).await?;
    let current = shape(&store::lock(&mut tx, &keys).await?);
    let checked = validate(data.as_ref(), &current);
    if !checked.general.is_empty() {
        return Err(checked.into_error());
    }
    let pairs: Vec<(&str, &str)> = checked.changes.iter().map(|c| (c.key.as_str(), c.new.as_str())).collect();
    store::save(&mut tx, &pairs).await?;
    let entries: Vec<Entry<'_>> = checked
        .changes
        .iter()
        .map(|c| store::entry(user.id(), &c.key, Some(json!({"value": c.old})), json!({"value": c.new})))
        .collect();
    platform::audit::record_many(&mut tx, entries).await?;
    tx.commit().await?;
    st.core.django_cache.delete(&[GENERATION]).await;
    let saved = applied(&current, &checked.changes);
    Ok(envelope::ok_with(&Message::general("Mobile app versions saved."), &saved))
}

#[cfg(test)]
#[path = "versions_tests.rs"]
mod tests;
