//! Location dropdowns and the public filter lists.
//!
//! | Route | Django | Answer |
//! |---|---|---|
//! | `dashboard/location/{countries,states,zones}/list/` | `location_views.py::{Country,State,Zone}ListApi` | `[{id, name}]` by name |
//! | `public/list/country/` | `common_views.py::LcCountryAPI` | `{countries: [{id, name}]}` |
//! | `public/list/state/?country_id=` | `LcStateAPI` | `{states: [{id, name}]}` |
//! | `public/list/district/?state_id=` | `LcDistrictAPI` (districts of the state's zones) | `{districts: [{id, name}]}` |
//! | `public/list/college/?district_id=` | `LcCollegeAPI` | `{colleges: [{id, title}], departments: [{id, title}]}` |
//!
//! Every list ends its order with `id` (W1-B16: Django's public lists had no
//! order at all, the dropdowns ordered by a name that is not unique). A
//! missing filter id keeps Django's answer: `field IS NULL`, so no rows; the
//! public lists have no caller in the workspace (team decision).
//!
//! The dropdowns are cached for 60 s ([ADR 0016](../../../docs/adr/0016-sixty-second-freshness.md));
//! Django keeps its own copy for 10 minutes and clears it on its own writes.

use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::query_last;
use serde::Serialize;
use serde_json::json;
use sqlx::MySqlPool;

use crate::CatalogState;

/// One of the three location dropdowns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dropdown {
    /// `countries/list/`.
    Countries,
    /// `states/list/`.
    States,
    /// `zones/list/`.
    Zones,
}

impl Dropdown {
    fn sql(self) -> &'static str {
        match self {
            Self::Countries => "SELECT id, name FROM country ORDER BY name, id",
            Self::States => "SELECT id, name FROM state ORDER BY name, id",
            Self::Zones => "SELECT id, name FROM zone ORDER BY name, id",
        }
    }
}

/// `{id, name}`.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Named {
    id: String,
    name: String,
}

/// `{id, title}`.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Titled {
    id: String,
    title: String,
}

async fn load_dropdown(pool: &MySqlPool, kind: Dropdown) -> Result<Bytes, ApiError> {
    let rows: Vec<Named> = sqlx::query_as(kind.sql()).fetch_all(pool).await?;
    envelope::success_bytes(&rows).map_err(ApiError::internal)
}

async fn dropdown(st: &CatalogState, kind: Dropdown) -> ApiResult<Response> {
    let pool = st.core.pool.clone();
    let bytes = st
        .dropdowns
        .try_get_with(kind, async move { load_dropdown(&pool, kind).await })
        .await
        .map_err(|e| ApiError::internal(anyhow::anyhow!("{kind:?} dropdown: {e}")))?;
    Ok(envelope::json_bytes(StatusCode::OK, bytes))
}

/// `GET dashboard/location/countries/list/`.
pub async fn countries_dropdown(State(st): State<CatalogState>) -> ApiResult<Response> {
    dropdown(&st, Dropdown::Countries).await
}

/// `GET dashboard/location/states/list/`.
pub async fn states_dropdown(State(st): State<CatalogState>) -> ApiResult<Response> {
    dropdown(&st, Dropdown::States).await
}

/// `GET dashboard/location/zones/list/`.
pub async fn zones_dropdown(State(st): State<CatalogState>) -> ApiResult<Response> {
    dropdown(&st, Dropdown::Zones).await
}

/// `= ?` for a given id, `IS NULL` for a missing one (Django's `filter(x=None)`).
fn id_filter(column: &str, id: Option<&String>) -> String {
    if id.is_some() { format!("{column} = ?") } else { format!("{column} IS NULL") }
}

async fn named_where(pool: &MySqlPool, base: &str, column: &str, id: Option<&String>) -> Result<Vec<Named>, ApiError> {
    let sql = format!("{base} WHERE {} ORDER BY name, id", id_filter(column, id));
    let mut query = sqlx::query_as::<_, Named>(sqlx::AssertSqlSafe(sql));
    if let Some(id) = id {
        query = query.bind(id);
    }
    Ok(query.fetch_all(pool).await?)
}

/// `GET public/list/country/`.
pub async fn public_countries(State(st): State<CatalogState>) -> ApiResult<Response> {
    let rows: Vec<Named> =
        sqlx::query_as("SELECT id, name FROM country ORDER BY name, id").fetch_all(&st.core.pool).await?;
    Ok(envelope::ok(&json!({ "countries": rows })))
}

/// `GET public/list/state/?country_id=`.
pub async fn public_states(State(st): State<CatalogState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let country = query_last(raw.as_deref(), "country_id");
    let rows = named_where(&st.core.pool, "SELECT id, name FROM state", "country_id", country.as_ref()).await?;
    Ok(envelope::ok(&json!({ "states": rows })))
}

/// `GET public/list/district/?state_id=`: the districts of the state's zones.
pub async fn public_districts(State(st): State<CatalogState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let state = query_last(raw.as_deref(), "state_id");
    let rows = named_where(
        &st.core.pool,
        "SELECT d.id, d.name FROM district d JOIN zone z ON z.id = d.zone_id",
        "z.state_id",
        state.as_ref(),
    )
    .await?;
    Ok(envelope::ok(&json!({ "districts": rows })))
}

/// `GET public/list/college/?district_id=`: the district's colleges and every
/// department.
pub async fn public_colleges(State(st): State<CatalogState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let district = query_last(raw.as_deref(), "district_id");
    let sql = format!(
        "SELECT id, title FROM organization WHERE org_type = 'College' AND {} ORDER BY title, id",
        id_filter("district_id", district.as_ref())
    );
    let mut query = sqlx::query_as::<_, Titled>(sqlx::AssertSqlSafe(sql));
    if let Some(id) = &district {
        query = query.bind(id);
    }
    let pool = &st.core.pool;
    let (colleges, departments) = tokio::try_join!(
        query.fetch_all(pool),
        sqlx::query_as::<_, Titled>("SELECT id, title FROM department ORDER BY title, id").fetch_all(pool),
    )?;
    Ok(envelope::ok(&json!({ "colleges": colleges, "departments": departments })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_id_is_is_null() {
        assert_eq!(id_filter("x", None), "x IS NULL");
        assert_eq!(id_filter("x", Some(&String::new())), "x = ?");
    }
}
