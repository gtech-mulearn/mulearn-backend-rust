//! `GET register/user-country/`, `user-state/?country=` and
//! `user-zone/?state=` (Django's `UserCountryAPI`, `UserStateAPI` and
//! `UserZoneAPI`): public, the token ignored.
//!
//! - `user-country/`: `[{country_name}]`, every country by name and id,
//!   kept 60 s ([ADR 0016](../../../docs/adr/0016-sixty-second-freshness.md);
//!   Django kept it 10 minutes).
//! - `user-state/`: `[{state_name}]`, the states of the country named
//!   `country` (compared as MySQL compares names), by name and id.
//! - `user-zone/`: `[{zone_name}]`, the zones of the state named `state`.
//!
//! W2-REG-17: Django answered `{}` with a message when the country or state
//! was unknown or had nothing under it, and a bare list otherwise, and the
//! zone route said "for given country". Here the answer is always a list,
//! empty with Django's message (the zone one says "state").

use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use bytes::Bytes;
use moka::future::Cache;
use platform::envelope::{self, ApiResult, Message};
use platform::memo;
use platform::pagination::query_last;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::AccountsState;

/// The country list, kept 60 s.
pub fn country_cache() -> Cache<(), Bytes> {
    Cache::builder().max_capacity(1).time_to_live(Duration::from_mins(1)).build()
}

/// `[{<key>: name}]` from names.
///
/// ```
/// assert_eq!(accounts::places::named(vec!["A".into()], "zone_name"), [serde_json::json!({"zone_name": "A"})]);
/// ```
pub fn named(names: Vec<String>, key: &str) -> Vec<Value> {
    names.into_iter().map(|n| json!({ key: n })).collect()
}

/// A list answer: the names, or `[]` with `empty` when there are none.
fn listed(names: Vec<String>, key: &str, empty: &str) -> Response {
    if names.is_empty() {
        return envelope::ok_with(&Message::general(empty), &json!([]));
    }
    envelope::ok(&named(names, key))
}

/// The names `sql` selects for one bound name.
async fn names(pool: &MySqlPool, sql: &'static str, name: Option<&str>) -> sqlx::Result<Vec<String>> {
    let Some(name) = name else { return Ok(Vec::new()) };
    sqlx::query_scalar(sql).bind(name).fetch_all(pool).await
}

/// Whether a row of `table` has the name (one of two fixed tables).
async fn exists(pool: &MySqlPool, sql: &'static str, name: Option<&str>) -> sqlx::Result<bool> {
    let Some(name) = name else { return Ok(false) };
    sqlx::query_scalar::<_, i64>(sql).bind(name).fetch_one(pool).await.map(|n| n > 0)
}

/// `GET user-country/`.
pub async fn countries(State(st): State<AccountsState>) -> ApiResult<Response> {
    let pool = st.core.pool.clone();
    memo::envelope(&st.countries, (), "user_countries", async move {
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM country ORDER BY name, id")
            .fetch_all(&pool)
            .await
            .map_err(|e| e.to_string())?;
        envelope::success_bytes(&named(names, "country_name")).map_err(|e| e.to_string())
    })
    .await
}

/// `GET user-state/?country=`.
pub async fn states(State(st): State<AccountsState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let country = query_last(raw.as_deref(), "country");
    let pool = &st.core.pool;
    if !exists(pool, "SELECT COUNT(*) FROM country WHERE name = ?", country.as_deref()).await? {
        return Ok(listed(Vec::new(), "state_name", "No country data available"));
    }
    let found = names(
        pool,
        "SELECT s.name FROM state s WHERE s.country_id = (SELECT id FROM country WHERE name = ? ORDER BY id LIMIT 1)
         ORDER BY s.name, s.id",
        country.as_deref(),
    )
    .await?;
    Ok(listed(found, "state_name", "No state data available for given country"))
}

/// `GET user-zone/?state=`.
pub async fn zones(State(st): State<AccountsState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let state = query_last(raw.as_deref(), "state");
    let pool = &st.core.pool;
    if !exists(pool, "SELECT COUNT(*) FROM state WHERE name = ?", state.as_deref()).await? {
        return Ok(listed(Vec::new(), "zone_name", "No state data available"));
    }
    let found = names(
        pool,
        "SELECT z.name FROM zone z WHERE z.state_id = (SELECT id FROM state WHERE name = ? ORDER BY id LIMIT 1)
         ORDER BY z.name, z.id",
        state.as_deref(),
    )
    .await?;
    Ok(listed(found, "zone_name", "No zone data available for given state"))
}
