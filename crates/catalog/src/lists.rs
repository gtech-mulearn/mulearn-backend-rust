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
//! The dropdowns, and the skill dropdown of [`crate::skills`], are cached
//! for 60 s ([ADR 0016](../../../docs/adr/0016-sixty-second-freshness.md));
//! a location or skill write through this instance drops them at once.
//! Django keeps its own location copies for 10 minutes and clears them on
//! its own writes.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use moka::future::Cache;
use platform::envelope::{self, ApiError, ApiResult};
use platform::memo;
use platform::pagination::query_last;
use serde::Serialize;
use serde_json::json;
use sqlx::MySqlPool;

use crate::CatalogState;

/// One of the cached dropdowns: the three location lists and the skills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dropdown {
    /// `countries/list/`.
    Countries,
    /// `states/list/`.
    States,
    /// `zones/list/`.
    Zones,
    /// `dashboard/skill/dropdown/`: the active skills.
    Skills,
}

impl Dropdown {
    /// The name a failed load is logged under.
    const fn label(self) -> &'static str {
        match self {
            Self::Countries => "country dropdown",
            Self::States => "state dropdown",
            Self::Zones => "zone dropdown",
            Self::Skills => "skill dropdown",
        }
    }

    fn sql(self) -> &'static str {
        match self {
            Self::Countries => "SELECT id, name FROM country ORDER BY name, id",
            Self::States => "SELECT id, name FROM state ORDER BY name, id",
            Self::Zones => "SELECT id, name FROM zone ORDER BY name, id",
            Self::Skills => crate::skills::DROPDOWN_SQL,
        }
    }
}

/// `{id, name}`.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub(crate) struct Named {
    id: String,
    name: String,
}

/// `{id, title}`: a row named by its id, with its title.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub(crate) struct Titled {
    pub(crate) id: String,
    pub(crate) title: String,
}

/// The envelope bytes of `kind`, read now.
async fn load_dropdown(pool: &MySqlPool, kind: Dropdown) -> Result<Bytes, ApiError> {
    let bytes = if kind == Dropdown::Skills {
        let rows: Vec<crate::skills::Choice> = sqlx::query_as(kind.sql()).fetch_all(pool).await?;
        envelope::success_bytes(&rows)
    } else {
        let rows: Vec<Named> = sqlx::query_as(kind.sql()).fetch_all(pool).await?;
        envelope::success_bytes(&rows)
    };
    bytes.map_err(ApiError::internal)
}

/// The dropdowns as ready envelope bytes, kept 60 s and built once
/// when many requests ask together. Entries are keyed by a generation that
/// [`Self::invalidate`] moves on, so a build that read the rows before a
/// write lands under a key no later request asks for: moka's
/// `invalidate_all` alone would keep such a build's result.
#[derive(Clone)]
pub struct Dropdowns {
    cache: Cache<(Dropdown, u64), Bytes>,
    generation: Arc<AtomicU64>,
}

impl Default for Dropdowns {
    fn default() -> Self {
        Self::new()
    }
}

impl Dropdowns {
    /// Empty dropdowns.
    pub fn new() -> Self {
        let cache = Cache::builder().max_capacity(8).time_to_live(Duration::from_mins(1)).build();
        Self { cache, generation: Arc::default() }
    }

    /// The cached bytes of `kind`, or `load`'s, built once for requests
    /// that ask together.
    async fn get_with<F>(&self, kind: Dropdown, load: F) -> ApiResult<Bytes>
    where
        F: Future<Output = Result<Bytes, ApiError>>,
    {
        let generation = self.generation.load(Ordering::Acquire);
        memo::get_or_build(&self.cache, (kind, generation), kind.label(), load).await
    }

    /// After a committed write: the next request reads the rows again.
    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.cache.invalidate_all();
    }
}

/// The 200 answer of dropdown `kind`, from the cache or read now.
pub(crate) async fn dropdown(st: &CatalogState, kind: Dropdown) -> ApiResult<Response> {
    let pool = st.core.pool.clone();
    let bytes = st.dropdowns.get_with(kind, async move { load_dropdown(&pool, kind).await }).await?;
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

    /// A build that read the rows before a write must not be served after
    /// it: moka's `invalidate_all` alone keeps what a running build inserts.
    #[tokio::test]
    async fn a_build_running_across_a_write_is_not_kept() {
        let dropdowns = Dropdowns::new();
        let (started, building) = tokio::sync::oneshot::channel::<()>();
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let slow = dropdowns.clone();
        let before = tokio::spawn(async move {
            slow.get_with(Dropdown::Zones, async move {
                started.send(()).unwrap();
                wait.await.unwrap();
                Ok(Bytes::from_static(b"before"))
            })
            .await
        });
        building.await.unwrap();
        dropdowns.invalidate();
        release.send(()).unwrap();
        assert_eq!(before.await.unwrap().unwrap(), "before", "the running request gets its build");
        let after = dropdowns.get_with(Dropdown::Zones, async { Ok(Bytes::from_static(b"after")) }).await.unwrap();
        assert_eq!(after, "after", "the next request reads again");
    }
}
