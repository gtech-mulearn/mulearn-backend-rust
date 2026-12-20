//! `GET notification/`: the caller's own rows and the broadcasts they see,
//! as one list.
//!
//! Query parameters, read as Django's `NotificationListView` reads them:
//! `isRead` (or `is_read`; true only for "true" in any case), `type`
//! (repeatable), `category`, `fromDate` / `toDate` (or `from_date` /
//! `to_date`; ISO date or datetime, an unreadable value is ignored),
//! `sortBy` (or `sort_by`; `created_at` or the default `-created_at`),
//! `page` (default 1) and `page_size` (1..=100, default 20; a non-integer in
//! either resets both).
//!
//! Two fixes (INTENDED in parity): rows with the same `created_at` second
//! are ordered by source and id, so pages never repeat or skip a row
//! (W2-NTF-5); and a bare `toDate=2026-08-14` covers that whole day, as the
//! view says, where Python 3.10 read it as midnight.

use std::fmt::Write as _;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiResult, ok};
use platform::pagination::{query_all, query_last};
use platform::sql::{Arg, marks};
use platform::time::{drf_datetime, now_micros};
use platform::{bind_args, dateparse, py};
use serde::Serialize;
use sqlx::MySqlPool;

use crate::NotifyState;
use crate::audience::{VISIBLE, visible_args};
use crate::ids::NotifId;

/// Largest `page_size`.
pub const MAX_PAGE_SIZE: u64 = 100;
/// `page_size` when it is missing or a paging value is not an integer.
pub const DEFAULT_PAGE_SIZE: u64 = 20;

/// The row filters, applied to both sources.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filters {
    /// Read (`Some(true)`) or unread rows only.
    pub is_read: Option<bool>,
    /// `type` values; a broadcast without a type matches none.
    pub types: Vec<String>,
    /// One category.
    pub category: Option<String>,
    /// Created at or after (naive UTC).
    pub from: Option<NaiveDateTime>,
    /// Created at or before (naive UTC).
    pub to: Option<NaiveDateTime>,
}

/// The parsed query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedQuery {
    /// Row filters.
    pub filters: Filters,
    /// Newest first (the default).
    pub descending: bool,
    /// 1-based page.
    pub page: u64,
    /// Rows per page.
    pub page_size: u64,
}

impl FeedQuery {
    /// Reads the raw query string.
    ///
    /// ```
    /// use notify::feed::list::FeedQuery;
    /// let q = FeedQuery::parse(Some("isRead=TRUE&type=A&type=B&sortBy=created_at&page=2&page_size=500"));
    /// assert_eq!((q.filters.is_read, q.filters.types.len(), q.descending, q.page, q.page_size), (Some(true), 2, false, 2, 100));
    /// let d = FeedQuery::parse(Some("is_read=yes&page=3&page_size=x&sortBy=title"));
    /// assert_eq!((d.filters.is_read, d.descending, d.page, d.page_size), (Some(false), true, 1, 20));
    /// ```
    pub fn parse(raw: Option<&str>) -> Self {
        let get = |a: &str, b: &str| query_last(raw, a).or_else(|| query_last(raw, b));
        let filters = Filters {
            is_read: get("isRead", "is_read").map(|v| v.to_lowercase() == "true"),
            types: query_all(raw, "type"),
            category: query_last(raw, "category").filter(|c| !c.is_empty()),
            from: get("fromDate", "from_date").and_then(|v| range_bound(&v, false)),
            to: get("toDate", "to_date").and_then(|v| range_bound(&v, true)),
        };
        let page = query_last(raw, "page").map_or(Some(1), |v| py::int(&v));
        let size = query_last(raw, "page_size").map_or(Some(i128::from(DEFAULT_PAGE_SIZE)), |v| py::int(&v));
        let (page, page_size) = match (page, size) {
            (Some(p), Some(s)) => {
                (p.clamp(1, i128::from(u64::MAX)) as u64, s.clamp(1, i128::from(MAX_PAGE_SIZE)) as u64)
            }
            _ => (1, DEFAULT_PAGE_SIZE),
        };
        let descending = get("sortBy", "sort_by").as_deref() != Some("created_at");
        Self { filters, descending, page, page_size }
    }
}

/// One `fromDate` / `toDate` value (Django's `_parse_range_date`): a
/// datetime as sent, a date as the start of that day, or for `toDate`
/// (`end_of_day`) its last microsecond.
///
/// ```
/// use notify::feed::list::range_bound;
/// let t = |s: &str, end: bool| range_bound(s, end).map(|t| t.to_string());
/// assert_eq!(t("2026-08-14", true).as_deref(), Some("2026-08-14 23:59:59.999999"));
/// assert_eq!(t("2026-08-14", false).as_deref(), Some("2026-08-14 00:00:00"));
/// assert_eq!(t("2026-8-4", true).as_deref(), Some("2026-08-04 23:59:59.999999"));
/// assert_eq!(t("2026-08-14T10:00+01:00", true).as_deref(), Some("2026-08-14 09:00:00"));
/// assert_eq!(t("2026-02-30", true), None);
/// assert_eq!(t("", true), None);
/// ```
pub fn range_bound(text: &str, end_of_day: bool) -> Option<NaiveDateTime> {
    if text.is_empty() {
        return None;
    }
    let day = |d: NaiveDate| {
        if end_of_day { d.and_hms_micro_opt(23, 59, 59, 999_999) } else { Some(d.and_time(NaiveTime::MIN)) }
    };
    match dateparse::parse_datetime(text) {
        Some(t) if end_of_day && dateparse::is_iso_date(text) => day(t.date()),
        Some(t) => Some(t),
        None => dateparse::parse_date(text).and_then(day),
    }
}

/// The receipt that marks broadcast `b` read by the user bound at `?`.
const READ_RECEIPT: &str = "SELECT 1 FROM broadcast_notification_read r \
     WHERE r.broadcast_id = b.id AND r.user_id = ? AND r.read_at IS NOT NULL";

/// The user's own rows: not archived, not expired.
const PERSONAL: &str = "SELECT n.id AS f_id, n.type AS f_type, n.category AS f_category, n.title AS f_title, \
     n.description AS f_description, n.entity_type AS f_entity_type, n.entity_id AS f_entity_id, \
     (n.is_read <> 0) AS f_is_read, n.read_at AS f_read_at, (n.is_archived <> 0) AS f_is_archived, \
     n.created_at AS f_created_at, 'personal' AS f_source, n.redirect_url AS f_redirect_url \
     FROM notification n WHERE n.user_id = ? AND n.is_archived = 0 AND (n.expires_at IS NULL OR n.expires_at > ?)";

/// One side of the feed: its SQL and the values of its `?`.
fn side(sql: &str, args: Vec<Arg>, cols: [&str; 3], f: &Filters, user: &str, read: [&str; 2]) -> (String, Vec<Arg>) {
    let (mut sql, mut args) = (sql.to_owned(), args);
    let [type_col, category_col, created_col] = cols;
    if let Some(is_read) = f.is_read {
        let term = read[usize::from(!is_read)];
        sql.push_str(term);
        args.extend(std::iter::repeat_n(Arg::Str(user.to_owned()), term.matches('?').count()));
    }
    if !f.types.is_empty() {
        let _ = write!(sql, " AND {type_col} IN ({})", marks(f.types.len()));
        args.extend(f.types.iter().cloned().map(Arg::Str));
    }
    if let Some(category) = &f.category {
        let _ = write!(sql, " AND {category_col} = ?");
        args.push(Arg::Str(category.clone()));
    }
    for (bound, op) in [(f.from, ">="), (f.to, "<=")] {
        if let Some(t) = bound {
            let _ = write!(sql, " AND {created_col} {op} ?");
            args.push(Arg::Time(t));
        }
    }
    (sql, args)
}

/// Both sides as one `UNION ALL`, with the values of its `?`.
pub fn feed_sql(user: &str, now: NaiveDateTime, f: &Filters) -> (String, Vec<Arg>) {
    let personal = side(
        PERSONAL,
        vec![Arg::Str(user.to_owned()), Arg::Time(now)],
        ["n.type", "n.category", "n.created_at"],
        f,
        user,
        [" AND n.is_read <> 0", " AND n.is_read = 0"],
    );
    let broadcast_sql = format!(
        "SELECT b.id, b.notif_type, b.category, b.title, b.description, b.entity_type, b.entity_id, \
         EXISTS ({READ_RECEIPT}), \
         (SELECT r.read_at FROM broadcast_notification_read r \
          WHERE r.broadcast_id = b.id AND r.user_id = ? AND r.read_at IS NOT NULL LIMIT 1), \
         0, b.created_at, 'broadcast', b.url \
         FROM broadcast_notification b WHERE {VISIBLE} \
         AND NOT EXISTS (SELECT 1 FROM broadcast_notification_read r \
          WHERE r.broadcast_id = b.id AND r.user_id = ? AND r.archived_at IS NOT NULL)"
    );
    let mut args = vec![Arg::Str(user.to_owned()), Arg::Str(user.to_owned())];
    args.extend(visible_args(user, now));
    args.push(Arg::Str(user.to_owned()));
    let (read, unread) = (format!(" AND EXISTS ({READ_RECEIPT})"), format!(" AND NOT EXISTS ({READ_RECEIPT})"));
    let broadcast =
        side(&broadcast_sql, args, ["b.notif_type", "b.category", "b.created_at"], f, user, [&read, &unread]);
    let mut all = personal.1;
    all.extend(broadcast.1);
    (format!("{} UNION ALL {}", personal.0, broadcast.0), all)
}

/// How many feed rows match `f`.
pub async fn count(pool: &MySqlPool, user: &str, now: NaiveDateTime, f: &Filters) -> sqlx::Result<i64> {
    let (sql, args) = feed_sql(user, now, f);
    let sql = format!("SELECT COUNT(*) FROM ({sql}) AS feed");
    bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), args).fetch_one(pool).await
}

/// One feed row. Every column has an `f_` alias so both sides of the
/// `UNION ALL` line up by name, as in Django's queryset.
#[derive(sqlx::FromRow)]
#[allow(clippy::struct_field_names)]
struct Row {
    f_id: String,
    f_type: Option<String>,
    f_category: String,
    f_title: String,
    f_description: String,
    f_entity_type: Option<String>,
    f_entity_id: Option<String>,
    f_is_read: i64,
    f_read_at: Option<NaiveDateTime>,
    f_is_archived: i64,
    f_created_at: NaiveDateTime,
    f_source: String,
    f_redirect_url: Option<String>,
}

/// One feed item.
#[derive(Debug, Serialize)]
pub struct Item {
    id: String,
    r#type: Option<String>,
    category: String,
    title: String,
    description: String,
    entity_type: Option<String>,
    entity_id: Option<String>,
    is_read: bool,
    is_archived: bool,
    created_at: String,
    read_at: Option<String>,
    source: String,
    redirect_url: Option<String>,
}

impl From<Row> for Item {
    fn from(r: Row) -> Self {
        Self {
            id: NotifId::shown(&r.f_id),
            r#type: r.f_type,
            category: r.f_category,
            title: r.f_title,
            description: r.f_description,
            entity_type: r.f_entity_type,
            entity_id: r.f_entity_id,
            is_read: r.f_is_read != 0,
            is_archived: r.f_is_archived != 0,
            created_at: drf_datetime(r.f_created_at),
            read_at: r.f_read_at.map(drf_datetime),
            source: r.f_source,
            redirect_url: r.f_redirect_url,
        }
    }
}

#[derive(Serialize)]
struct Answer {
    count: i64,
    page: u64,
    page_size: u64,
    results: Vec<Item>,
}

/// The handler.
pub async fn list(State(st): State<NotifyState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let q = FeedQuery::parse(raw.as_deref());
    let (pool, now) = (&st.core.pool, now_micros());
    let offset = u128::from(q.page - 1) * u128::from(q.page_size);
    let rows = async {
        // A page past any possible row needs no query (Django answered 500 past 2^64).
        let Ok(offset) = i64::try_from(offset) else { return Ok(Vec::new()) };
        let dir = if q.descending { "DESC" } else { "ASC" };
        let (sql, args) = feed_sql(user.id(), now, &q.filters);
        let sql = format!("{sql} ORDER BY f_created_at {dir}, f_source {dir}, f_id {dir} LIMIT ? OFFSET ?");
        bind_args!(sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql)), args)
            .bind(q.page_size as i64)
            .bind(offset)
            .fetch_all(pool)
            .await
    };
    let (count, rows) = tokio::try_join!(count(pool, user.id(), now, &q.filters), rows)?;
    let results = rows.into_iter().map(Item::from).collect();
    Ok(ok(&Answer { count, page: q.page, page_size: q.page_size, results }))
}
