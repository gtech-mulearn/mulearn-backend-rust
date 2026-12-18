//! The public event calendars (`calendar_view.py`: `EventCalendar`,
//! `IGEventCalendar`, `CampusEventCalendar`, `CompanyEventCalendar`).
//!
//! `GET calendar/events/`, `calendar/ig/{id}/events/`,
//! `calendar/campus/{id}/events/` and `calendar/company/{id}/events/` answer
//! `{upcoming, ongoing, completed}`, each a list of
//! `{id, title, slug, status, start, end, venue_type, organiser_name,
//! category_name, is_featured}` (`EventCalendarItemSerializer`). Listed
//! events are published (upcoming), ongoing or completed, and not deleted.
//! The IG, campus and company calendars keep the events scoped to or
//! organised by that IG or organisation; an unknown id is 400
//! `Interest Group not found`, `Campus not found` or `Company not found`.
//! `month=YYYY-MM` keeps events starting in that UTC month; `status`
//! (`upcoming`, `ongoing`, `completed`) keeps one bucket and anything else
//! keeps all; the all-events calendar also takes `scope`.
//!
//! What differs from Django:
//! - only events the viewer may see are listed ([`::events::visibility`],
//!   W1-B33);
//! - a malformed month is a 400, and the order breaks ties on the id
//!   (W1-B9);
//! - the id is trimmed once (W1-B10);
//! - the anonymous answer is cached per calendar, month, scope and status
//!   for 60 s, and the public calendars share one limit of 60 calls a
//!   minute per client (W1-B9).

use std::sync::Arc;

use ::events::visibility::{self, Viewer};
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::{AuthUser, MaybeUser};
use platform::bind_args;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::query_last;
use platform::sql::Arg;
use platform::time::drf_datetime;
use serde::Serialize;
use sqlx::MySqlPool;

use crate::buckets::{self, Bucket, Buckets};
use crate::window::{self, Month};
use crate::{CalendarState, Entity};

/// Columns of one calendar event (events `e`, categories `c`, organiser IG
/// `oig`, organiser organisation `oorg`).
pub const SELECT: &str = "SELECT e.id, e.title, e.slug, e.status, e.start_datetime, e.end_datetime, e.venue_type,
        e.organiser_type, e.is_featured, c.name AS category_name, oig.name AS organiser_ig_name,
        oorg.title AS organiser_org_title";

/// The joins behind [`SELECT`].
pub const FROM: &str = "FROM events e
        LEFT JOIN categories c ON c.id = e.category_id
        LEFT JOIN interest_group oig ON oig.id = e.organiser_ig_id
        LEFT JOIN organization oorg ON oorg.id = e.organiser_org_id";

/// Not deleted, and in a listed status.
pub const LISTED: &str = "e.deleted_at IS NULL AND e.status IN ('published', 'ongoing', 'completed')";

/// One calendar event.
#[derive(Debug, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub slug: Option<String>,
    pub status: String,
    pub start_datetime: NaiveDateTime,
    pub end_datetime: NaiveDateTime,
    pub venue_type: String,
    pub organiser_type: String,
    pub is_featured: bool,
    pub category_name: Option<String>,
    pub organiser_ig_name: Option<String>,
    pub organiser_org_title: Option<String>,
}

/// One event in an answer.
#[derive(Debug, Serialize)]
pub struct Item {
    id: String,
    title: String,
    slug: Option<String>,
    status: String,
    start: String,
    end: String,
    venue_type: String,
    organiser_name: String,
    category_name: Option<String>,
    is_featured: bool,
}

impl From<Row> for Item {
    fn from(r: Row) -> Self {
        // `get_organiser_name`: the organiser organisation or IG, else "muLearn".
        let organiser = match r.organiser_type.as_str() {
            "campus" | "company" => r.organiser_org_title,
            "global_ig" | "campus_ig" => r.organiser_ig_name,
            _ => None,
        };
        Self {
            id: r.id,
            title: r.title,
            slug: r.slug,
            status: r.status,
            start: drf_datetime(r.start_datetime),
            end: drf_datetime(r.end_datetime),
            venue_type: r.venue_type,
            organiser_name: organiser.unwrap_or_else(|| "muLearn".to_owned()),
            category_name: r.category_name,
            is_featured: r.is_featured,
        }
    }
}

/// `rows` in their buckets (each row's status is listed).
pub fn bucketed(rows: Vec<Row>) -> Buckets<Item> {
    let mut out = Buckets::default();
    for r in rows {
        if let Some(b) = buckets::event(&r.status) {
            out.push(b, Item::from(r), usize::MAX);
        }
    }
    out
}

/// The cache key of one anonymous event calendar answer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    /// `None`: every event.
    entity: Option<Entity>,
    /// Trimmed and lower-cased; empty for every event.
    id: String,
    month: Option<Month>,
    /// Lower-cased; the all-events calendar only.
    scope: Option<String>,
    status: Option<Bucket>,
}

/// The answer bytes, or `None` when the IG or organisation does not exist.
async fn build(pool: &MySqlPool, key: &Key, viewer: &Viewer) -> Result<Option<Bytes>, ApiError> {
    let mut args = Vec::new();
    let seen = visibility::condition(viewer, &mut args);
    let mut filter = format!("{LISTED} AND {seen}");
    if let Some(entity) = key.entity {
        let Some(id) = entity.find(pool, &key.id).await? else { return Ok(None) };
        filter.push_str(match entity {
            Entity::Ig => " AND (e.scope_ig_id = ? OR e.organiser_ig_id = ?)",
            Entity::College | Entity::Company => " AND (e.scope_org_id = ? OR e.organiser_org_id = ?)",
        });
        args.extend([Arg::Str(id.clone()), Arg::Str(id)]);
    }
    if let Some(month) = key.month {
        let (start, end) = month.bounds();
        filter.push_str(" AND e.start_datetime >= ? AND e.start_datetime < ?");
        args.extend([Arg::Time(start), Arg::Time(end)]);
    }
    if let Some(scope) = &key.scope {
        filter.push_str(" AND e.scope = ?");
        args.push(Arg::Str(scope.clone()));
    }
    if let Some(status) = key.status {
        filter.push_str(" AND e.status = ?");
        args.push(Arg::Str(status.event_status().to_owned()));
    }
    let sql = format!("{SELECT} {FROM} WHERE {filter} ORDER BY e.start_datetime, e.id");
    let rows: Vec<Row> = bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args).fetch_all(pool).await?;
    envelope::success_bytes(&bucketed(rows)).map(Some).map_err(ApiError::internal)
}

async fn calendar(
    st: &CalendarState,
    entity: Option<Entity>,
    client: &str,
    user: Option<&AuthUser>,
    id: &str,
    raw: Option<&str>,
) -> ApiResult<Response> {
    st.limiter.check(client)?;
    let id = id.trim().to_lowercase();
    let month = match (window::public_month(raw), entity) {
        (Ok(month), _) => month,
        (Err(bad), None) => return Err(bad),
        // Django looked the calendar up before reading the month.
        (Err(bad), Some(entity)) => {
            return Err(match entity.find(&st.core.pool, &id).await? {
                Some(_) => bad,
                None => ApiError::bad(entity.event_missing()),
            });
        }
    };
    let text = |k| query_last(raw, k).filter(|v| !v.is_empty());
    let key = Key {
        entity,
        id,
        month,
        scope: if entity.is_none() { text("scope").map(|s| s.to_lowercase()) } else { None },
        status: text("status").and_then(|s| Bucket::named(&s)),
    };
    let bytes = if let Some(user) = user {
        build(&st.core.pool, &key, &Viewer::User(user.id().to_owned())).await?
    } else {
        let pool = st.core.pool.clone();
        st.events
            .try_get_with(key.clone(), async move { build(&pool, &key, &Viewer::Anonymous).await })
            .await
            .map_err(|e: Arc<ApiError>| ApiError::internal(anyhow::anyhow!("event calendar: {e}")))?
    };
    // Only a calendar of one IG or organisation can be missing.
    let Some(bytes) = bytes else {
        return Err(entity.map_or_else(
            || ApiError::internal(anyhow::anyhow!("the all-events calendar has no entity to miss")),
            |e| ApiError::bad(e.event_missing()),
        ));
    };
    Ok(envelope::json_bytes(StatusCode::OK, bytes))
}

/// `GET calendar/events/`.
pub async fn all(
    State(st): State<CalendarState>,
    ClientIp(ip): ClientIp,
    MaybeUser(user): MaybeUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    calendar(&st, None, &ip.to_string(), user.as_ref(), "", raw.as_deref()).await
}

/// `GET calendar/ig/{id}/events/`.
pub async fn ig(
    State(st): State<CalendarState>,
    ClientIp(ip): ClientIp,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    calendar(&st, Some(Entity::Ig), &ip.to_string(), user.as_ref(), &id, raw.as_deref()).await
}

/// `GET calendar/campus/{id}/events/`.
pub async fn campus(
    State(st): State<CalendarState>,
    ClientIp(ip): ClientIp,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    calendar(&st, Some(Entity::College), &ip.to_string(), user.as_ref(), &id, raw.as_deref()).await
}

/// `GET calendar/company/{id}/events/`.
pub async fn company(
    State(st): State<CalendarState>,
    ClientIp(ip): ClientIp,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    calendar(&st, Some(Entity::Company), &ip.to_string(), user.as_ref(), &id, raw.as_deref()).await
}
