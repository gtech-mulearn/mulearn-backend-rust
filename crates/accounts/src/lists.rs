//! The signup form's reference lists under `register/`: public, the token
//! ignored.
//!
//! | Route (`register/…`) | Method | Answer (`response`) | Django (`register_views.py`) |
//! |---|---|---|---|
//! | `role/list/` | GET | `{roles: [{id, title}]}` | `RoleAPI` |
//! | `colleges/` | GET | `{colleges: [{id, title}]}` | `CollegesAPI` |
//! | `department/list/` | GET | `{departments: [{id, title}]}` | `DepartmentAPI` (the query string is ignored) |
//! | `company/list/` | GET | `{companies: [{id, title}]}` | `CompanyAPI` |
//! | `country/list/` | GET | `{countries: [{id, name}]}` | `CountryAPI` |
//! | `community/list/` | GET | `{communities: [{id, title}]}` | `CommunityAPI` |
//! | `area-of-interest/list/` | GET | `{aois: [{id, name}]}`, active groups | `AreaOfInterestAPI` |
//! | `state/list/` | POST `country` | `{states: [{id, name}]}` | `StateAPI` |
//! | `district/list/` | POST `state` | `{districts: [{id, name}]}`, the state's zones | `DistrictAPI` |
//! | `schools/list/` | POST `district` | `{schools: [{id, title}]}` | `SchoolAPI` |
//! | `college/list/` | POST `district`, `search` | `{colleges, departments}` | `CollegeAPI` |
//!
//! Every list ends its order with `id` (W2-REG-13: Django's had no order or
//! a title alone). The GET lists are kept 60 s ([ADR 0016](../../../docs/adr/0016-sixty-second-freshness.md));
//! Django kept them 10 minutes. A missing filter id keeps Django's answer
//! (`IS NULL`, so no rows). A POST body that is not an object answers DRF's
//! 400 (W2-REG-16: Django 500), and a `search` that is not text "Not a valid
//! string." (W2-REG-15: Django 500).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{MethodRouter, get};
use bytes::Bytes;
use moka::future::Cache;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, CharSpec, Errors};
use platform::sql::{Arg, Where};
use platform::{bind_args, memo, py};
use serde_json::{Map, Value, json};
use sqlx::MySqlPool;

use crate::AccountsState;

/// Organisations as `(id, title)` rows.
const ORGS: &str = "SELECT id, title FROM organization";

/// Colleges a search, or a browse without a district, shows at most.
pub const SEARCH_CAP: u32 = 20;
/// Colleges a district browse shows at most (some districts have 200).
pub const DISTRICT_CAP: u32 = 500;

/// One of the lists that take no input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fixed {
    /// `role/list/`: every role.
    Roles,
    /// `colleges/`.
    Colleges,
    /// `department/list/`.
    Departments,
    /// `company/list/`.
    Companies,
    /// `country/list/`.
    Countries,
    /// `community/list/`.
    Communities,
    /// `area-of-interest/list/`: active interest groups.
    Interests,
}

impl Fixed {
    /// The answer's key, the label's key and the query (id, label).
    const fn spec(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Roles => ("roles", "title", "SELECT id, title FROM role ORDER BY title, id"),
            Self::Colleges => (
                "colleges",
                "title",
                "SELECT id, title FROM organization WHERE org_type = 'College' ORDER BY title, id",
            ),
            Self::Departments => ("departments", "title", "SELECT id, title FROM department ORDER BY title, id"),
            Self::Companies => (
                "companies",
                "title",
                "SELECT id, title FROM organization WHERE org_type = 'Company' ORDER BY title, id",
            ),
            Self::Countries => ("countries", "name", "SELECT id, name FROM country ORDER BY name, id"),
            Self::Communities => (
                "communities",
                "title",
                "SELECT id, title FROM organization WHERE org_type = 'Community' ORDER BY title, id",
            ),
            Self::Interests => {
                ("aois", "name", "SELECT id, name FROM interest_group WHERE status = 'active' ORDER BY name, id")
            }
        }
    }
}

/// `[{id, <label>}]` from `(id, label)` rows.
///
/// ```
/// let rows = vec![("1".to_owned(), "A".to_owned())];
/// assert_eq!(accounts::lists::labelled(rows, "name"), [serde_json::json!({"id": "1", "name": "A"})]);
/// ```
pub fn labelled(rows: Vec<(String, String)>, label: &str) -> Vec<Value> {
    rows.into_iter()
        .map(|(id, text)| {
            let mut item = Map::new();
            item.insert("id".into(), Value::String(id));
            item.insert(label.into(), Value::String(text));
            Value::Object(item)
        })
        .collect()
}

/// The fixed lists' envelope bytes, kept 60 s and built once for requests
/// that ask together. Entries are keyed by a generation that
/// [`Self::invalidate`] moves on (as `catalog::lists::Dropdowns`), so a list
/// built from rows read before a write lands under a key no later request
/// asks for: moka's `invalidate_all` alone would keep such a build's result.
#[derive(Clone)]
pub struct Cached {
    cache: Cache<(Fixed, u64), Bytes>,
    generation: Arc<AtomicU64>,
}

impl Default for Cached {
    fn default() -> Self {
        let cache = Cache::builder().max_capacity(16).time_to_live(Duration::from_mins(1)).build();
        Self { cache, generation: Arc::default() }
    }
}

impl Cached {
    /// The cached bytes of `kind`, or `load`'s, built once for requests
    /// that ask together.
    async fn get_with<F>(&self, kind: Fixed, load: F) -> ApiResult<Bytes>
    where
        F: Future<Output = Result<Bytes, ApiError>>,
    {
        let generation = self.generation.load(Ordering::Acquire);
        memo::get_or_build(&self.cache, (kind, generation), kind.spec().0, load).await
    }

    /// After a committed organisation or department write (the `orgs`
    /// routes): the next request reads the lists again.
    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.cache.invalidate_all();
    }
}

async fn load(pool: MySqlPool, kind: Fixed) -> Result<Bytes, ApiError> {
    let (key, label, sql) = kind.spec();
    let rows: Vec<(String, String)> = sqlx::query_as(sql).fetch_all(&pool).await?;
    envelope::success_bytes(&json!({ key: labelled(rows, label) })).map_err(ApiError::internal)
}

/// The GET route of `kind`.
pub fn fixed(kind: Fixed) -> MethodRouter<AccountsState> {
    get(move |State(st): State<AccountsState>| async move {
        let pool = st.core.pool.clone();
        let bytes = st.lists.get_with(kind, load(pool, kind)).await?;
        Ok::<_, ApiError>(envelope::json_bytes(StatusCode::OK, bytes))
    })
}

/// Django's `filter(column=value)`: `= ?` with the value as Python's
/// `str()`, `IS NULL` when it is missing or null.
fn by_id(w: &mut Where, column: &str, value: Option<&Value>) {
    match value {
        None | Some(Value::Null) => w.and(format!("{column} IS NULL"), []),
        Some(v) => w.and(format!("{column} = ?"), [Arg::Str(py::to_str(v))]),
    };
}

/// `(select, label)`: a query of `(id, label)` rows and the label's key.
type Labelled<'a> = (&'a str, &'a str);

async fn labelled_where(
    pool: &MySqlPool,
    (select, label): Labelled<'_>,
    w: &Where,
    order: &str,
) -> ApiResult<Vec<Value>> {
    let sql = format!("{select} WHERE {} ORDER BY {order}", w.sql());
    let rows: Vec<(String, String)> =
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_all(pool).await?;
    Ok(labelled(rows, label))
}

/// `POST state/list/`: the states of `country`.
pub async fn states(State(st): State<AccountsState>, headers: HeaderMap, bytes: Bytes) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let mut w = Where::default();
    by_id(&mut w, "country_id", body.get("country"));
    let rows = labelled_where(&st.core.pool, ("SELECT id, name FROM state", "name"), &w, "name, id").await?;
    Ok(envelope::ok(&json!({ "states": rows })))
}

/// `POST district/list/`: the districts of the zones of `state`.
pub async fn districts(State(st): State<AccountsState>, headers: HeaderMap, bytes: Bytes) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let mut w = Where::default();
    by_id(&mut w, "z.state_id", body.get("state"));
    let select = "SELECT d.id, d.name FROM district d JOIN zone z ON z.id = d.zone_id";
    let rows = labelled_where(&st.core.pool, (select, "name"), &w, "d.name, d.id").await?;
    Ok(envelope::ok(&json!({ "districts": rows })))
}

/// `POST schools/list/`: the schools of `district`.
pub async fn schools(State(st): State<AccountsState>, headers: HeaderMap, bytes: Bytes) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let mut w = Where::default();
    w.and("org_type = 'School'", []);
    by_id(&mut w, "district_id", body.get("district"));
    let rows = labelled_where(&st.core.pool, (ORGS, "title"), &w, "title, id").await?;
    Ok(envelope::ok(&json!({ "schools": rows })))
}

/// `search` as DRF's `CharField` reads it: trimmed text, numbers as text.
fn search(body: &Body) -> Result<Option<String>, ApiError> {
    let spec = CharSpec { max_length: None, allow_null: false, allow_blank: true, trim: true };
    match body.char("search", &spec, false) {
        Ok(text) => Ok(text.filter(|t| !t.is_empty())),
        Err(message) => {
            let mut e = Errors::default();
            e.add("search", message);
            Err(e.into_general_error())
        }
    }
}

/// `POST college/list/`: colleges by title, of `district` when it is set,
/// matching `search`; and every department. A search, or a browse without
/// a district, shows [`SEARCH_CAP`] colleges, a district browse
/// [`DISTRICT_CAP`].
pub async fn colleges(State(st): State<AccountsState>, headers: HeaderMap, bytes: Bytes) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let text = search(&body)?;
    let mut w = Where::default();
    w.and("org_type = 'College'", []);
    let district = body.get("district").filter(|v| py::truthy(v));
    if let Some(d) = district {
        w.and("district_id = ?", [Arg::Str(py::to_str(d))]);
    }
    w.search(&["title"], text.as_deref());
    let cap = if text.is_some() || district.is_none() { SEARCH_CAP } else { DISTRICT_CAP };
    let pool = &st.core.pool;
    let order = format!("title, id LIMIT {cap}");
    let all = Where::default();
    let (colleges, departments) = tokio::try_join!(
        labelled_where(pool, (ORGS, "title"), &w, &order),
        labelled_where(pool, ("SELECT id, title FROM department", "title"), &all, "title, id"),
    )?;
    Ok(envelope::ok(&json!({ "colleges": colleges, "departments": departments })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_null_id_matches_nothing() {
        let mut w = Where::default();
        by_id(&mut w, "x", None);
        by_id(&mut w, "y", Some(&Value::Null));
        by_id(&mut w, "z", Some(&json!(5)));
        assert_eq!(w.sql(), "x IS NULL AND y IS NULL AND z = ?");
        assert_eq!(w.args(), [Arg::Str("5".into())]);
    }

    #[test]
    fn search_reads_like_a_char_field() {
        let of = |v: Value| search(&Body::from_json(json!({ "search": v }).as_object().unwrap().clone()));
        assert_eq!(of(json!("  mec ")).unwrap(), Some("mec".into()));
        assert_eq!(of(json!("   ")).unwrap(), None, "blank is no search");
        assert_eq!(of(json!(12)).unwrap(), Some("12".into()));
        assert!(of(json!(["x"])).is_err());
        assert!(of(Value::Null).is_err(), "null is refused, as DRF refuses it");
        assert_eq!(search(&Body::default()).unwrap(), None);
    }

    #[test]
    fn every_fixed_list_ends_with_the_id() {
        for kind in [
            Fixed::Roles,
            Fixed::Colleges,
            Fixed::Departments,
            Fixed::Companies,
            Fixed::Countries,
            Fixed::Communities,
            Fixed::Interests,
        ] {
            assert!(kind.spec().2.ends_with(", id"), "{kind:?}");
        }
    }

    /// A list built from rows read before a write must not be served after
    /// it: moka's `invalidate_all` alone keeps what a running build inserts.
    #[tokio::test]
    async fn a_build_running_across_a_write_is_not_kept() {
        let lists = Cached::default();
        let kept = lists.get_with(Fixed::Roles, async { Ok(Bytes::from_static(b"kept")) }).await.unwrap();
        let cached = lists.get_with(Fixed::Roles, async { Ok(Bytes::from_static(b"other")) }).await.unwrap();
        assert_eq!((kept.as_ref(), cached.as_ref()), (&b"kept"[..], &b"kept"[..]), "kept until a write");
        let (started, building) = tokio::sync::oneshot::channel::<()>();
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let slow = lists.clone();
        let before = tokio::spawn(async move {
            slow.get_with(Fixed::Colleges, async move {
                started.send(()).unwrap();
                wait.await.unwrap();
                Ok(Bytes::from_static(b"before"))
            })
            .await
        });
        building.await.unwrap();
        lists.invalidate();
        release.send(()).unwrap();
        assert_eq!(before.await.unwrap().unwrap(), "before", "the running request gets its build");
        let after = lists.get_with(Fixed::Colleges, async { Ok(Bytes::from_static(b"after")) }).await.unwrap();
        assert_eq!(after, "after", "the next request reads again");
        let roles = lists.get_with(Fixed::Roles, async { Ok(Bytes::from_static(b"fresh")) }).await.unwrap();
        assert_eq!(roles, "fresh", "every list is read again");
    }
}
