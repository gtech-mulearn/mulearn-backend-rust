//! `GET app/version/`: minimum and latest mobile app version and the store
//! link per platform (`api/mobile_app/views.py::AppVersionAPI`).
//!
//! The six values live in `system_setting` (`app_<platform>_<field>`); an
//! unset one, or a missing row, is `""`. Rust reads the six rows by primary
//! key on every request instead of caching: an Admin save on Django then
//! shows at once, as Django's generation key makes it, with no cross-system
//! cache to keep in step.

use std::collections::HashMap;

use axum::extract::State;
use axum::response::Response;
use platform::envelope::{self, ApiResult};
use serde_json::{Map, Value};

use crate::SiteState;

/// Platforms, in Django's `PLATFORMS` order.
pub const PLATFORMS: [&str; 2] = ["android", "ios"];
/// Fields per platform, in Django's `FIELDS` order.
pub const FIELDS: [&str; 3] = ["min_version", "latest_version", "store_url"];

/// `{"android": {...}, "ios": {...}}` from the stored rows. Keys match
/// exactly: the collation would also return `APP_ANDROID_MIN_VERSION`.
///
/// ```
/// let v = site::appver::shape(&[("app_ios_store_url".into(), "https://x".into()), ("APP_IOS_MIN_VERSION".into(), "9.9.9".into())]);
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
            let value = stored.get(format!("app_{platform}_{field}").as_str()).copied().unwrap_or("");
            fields.insert(field.to_owned(), Value::from(value));
        }
        out.insert(platform.to_owned(), Value::Object(fields));
    }
    Value::Object(out)
}

/// `GET app/version/`.
pub async fn version(State(st): State<SiteState>) -> ApiResult<Response> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT `key`, value FROM system_setting WHERE `key` IN
         ('app_android_min_version', 'app_android_latest_version', 'app_android_store_url',
          'app_ios_min_version', 'app_ios_latest_version', 'app_ios_store_url')",
    )
    .fetch_all(&st.core.pool)
    .await?;
    Ok(envelope::ok(&shape(&rows)))
}
