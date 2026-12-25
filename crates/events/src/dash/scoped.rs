//! The scoped feeds (`scoped_views.py`): `GET dashboard/events/ig/{id}/`
//! (`IGEventListAPI`), `ig/cluster/{cluster}/` (`ClusterEventListAPI`),
//! `campus/{id}/` (`CampusEventListAPI`), `campus-ig/{id}/`
//! (`CampusIGEventListAPI`) and `company/{id}/` (`CompanyEventListAPI`).
//!
//! Each feed is the active events of one entity, searched by title and
//! city and sorted by start time (`sortBy=start_datetime`), otherwise by
//! id. Rows also pass the visibility rule, and their links
//! follow the list rule ([`Lister`]).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::Utc;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::paged::List;
use platform::pagination::{SortMap, query_last};
use platform::sql::{Arg, Where};
use serde_json::json;
use sqlx::MySqlConnection;

use super::browse::Lister;
use super::people;
use crate::EventsState;
use crate::rows::{ACTIVE, EventRow, FROM, SELECT};
use crate::visibility::{self, Viewer};

/// `sort_fields` of every scoped feed.
const SORT: SortMap = SortMap(&[("start_datetime", &["e.start_datetime"])]);

/// `search_fields` of every scoped feed.
const SEARCH: [&str; 2] = ["e.title", "e.venue_city"];

/// The ids of the interest groups of a cluster (`category__iexact`).
async fn cluster_igs(conn: &mut MySqlConnection, cluster: &str) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT id FROM interest_group WHERE LOWER(category) = LOWER(?) ORDER BY id")
        .bind(cluster)
        .fetch_all(conn)
        .await
}

/// Whether a row with this id exists in `table` (`organization` or
/// `interest_group`), matched on the stripped id as Django does.
async fn exists(conn: &mut MySqlConnection, table: &str, id: &str) -> sqlx::Result<bool> {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE id = ?)");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id.trim()).fetch_one(conn).await
}

/// The `IN (…)` term over `column` for `ids`, or a term that matches
/// nothing when there are none.
fn any_of(w: &mut Where, column: &str, ids: Vec<String>) {
    if ids.is_empty() {
        w.and("FALSE", []);
    } else {
        let marks = platform::sql::marks(ids.len());
        w.and(format!("{column} IN ({marks})"), ids.into_iter().map(Arg::Str));
    }
}

/// One feed page: the active events the caller may see under `scope`.
async fn feed(st: &EventsState, user: &AuthUser, raw: Option<&str>, scope: Where) -> ApiResult<Response> {
    let core = &st.core;
    let mut conn = core.pool.acquire().await?;
    let viewer = Viewer::user(&mut *conn, user.id()).await?;
    let karma = people::karma(&mut conn, user.id()).await?;
    drop(conn);
    let mut w = scope;
    w.and(ACTIVE, [Arg::Time(Utc::now().naive_utc())]);
    visibility::condition(&viewer, &mut w);
    let search = query_last(raw, "search").filter(|s| !s.is_empty());
    w.search(&SEARCH, search.as_deref());
    let select = format!("{SELECT} {FROM}");
    let list = List { count_from: FROM, select: &select, sort: SORT, tiebreak: "e.id", default_order: "e.id" };
    let page = list.fetch::<EventRow>(&core.pool, raw, &w.sql(), w.args()).await?;
    Lister { user_id: user.id(), karma, all_links: false }.respond(core, &page, None).await
}

/// `GET dashboard/events/ig/{ig_id}/`: events organised by or scoped to
/// the IG.
pub async fn ig(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    if !exists(&mut conn, "interest_group", &id).await? {
        return Err(ApiError::bad("Interest Group not found."));
    }
    drop(conn);
    let mut w = Where::default();
    w.and("(e.organiser_ig_id = ? OR e.scope_ig_id = ?)", [Arg::Str(id.clone()), Arg::Str(id)]);
    feed(&st, &user, raw.as_deref(), w).await
}

/// `GET dashboard/events/ig/cluster/{cluster}/`: events organised by the
/// IGs of a cluster. A cluster with no IG answers an empty page with
/// `totalPages: 0`, as Django's early return does.
pub async fn cluster(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(cluster): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let igs = cluster_igs(&mut conn, &cluster).await?;
    drop(conn);
    if igs.is_empty() {
        let pagination = json!({ "count": 0, "totalPages": 0, "isNext": false, "isPrev": false, "nextPage": null });
        return Ok(envelope::ok(&json!({ "data": [], "pagination": pagination })));
    }
    let mut w = Where::default();
    any_of(&mut w, "e.organiser_ig_id", igs);
    feed(&st, &user, raw.as_deref(), w).await
}

/// `GET dashboard/events/campus/{campus_id}/`: events scoped to or
/// organised by the campus, optionally only of one cluster's IGs.
pub async fn campus(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    if !exists(&mut conn, "organization", &id).await? {
        return Err(ApiError::bad("Campus not found."));
    }
    let mut w = Where::default();
    w.and("(e.scope_org_id = ? OR e.organiser_org_id = ?)", [Arg::Str(id.clone()), Arg::Str(id)]);
    if let Some(cluster) = query_last(raw.as_deref(), "cluster").filter(|c| !c.is_empty()) {
        let igs = cluster_igs(&mut conn, &cluster).await?;
        any_of(&mut w, "e.organiser_ig_id", igs);
    }
    drop(conn);
    feed(&st, &user, raw.as_deref(), w).await
}

/// `GET dashboard/events/campus-ig/{campus_ig_id}/`: events of one campus
/// IG chapter.
pub async fn campus_ig(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let mut w = Where::default();
    w.and("e.organiser_ci_id = ?", [Arg::Str(id)]);
    feed(&st, &user, raw.as_deref(), w).await
}

/// `GET dashboard/events/company/{company_id}/`: events the company
/// organises.
pub async fn company(
    State(st): State<EventsState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    if !exists(&mut conn, "organization", &id).await? {
        return Err(ApiError::bad("Company not found."));
    }
    drop(conn);
    let mut w = Where::default();
    w.and("e.organiser_org_id = ? AND e.organiser_type = 'company'", [Arg::Str(id)]);
    feed(&st, &user, raw.as_deref(), w).await
}
