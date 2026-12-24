//! `GET events/` and `GET events/distribution/`: Django's `CampusEventsAPI` and `CampusEventDistributionAPI`
//! (`api/dashboard/campus/events_views.py`, `get_campus_events_qs`).
//!
//! The college's events are the live ones (`deleted_at` unset) scoped to the campus or to one of its
//! chapters (`scope` `campus` or `campus_ig`, `scope_org_id` the college). The list leaves drafts out unless
//! `status` asks for a status; the distribution leaves them out too (Django counted drafts there,
//! W3-CMP-17), counting each tag once per event, most used first, ties in event order.
//!
//! `date_from` and `date_to` compare the start's UTC date, as Django did; a date Django could not read
//! answered 500 there and is a 400 here (W3-CMP-25).

use std::collections::HashMap;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Days, NaiveDateTime};
use platform::auth::AuthUser;
use platform::bind_args;
use platform::envelope::{self, ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::{drf_datetime, parse_date};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::FromRow;

use crate::CampusState;
use crate::staff::{self, NoCollege};

/// The college's live events (one `?`, the college).
pub const LIVE: &str = "e.deleted_at IS NULL AND e.scope IN ('campus', 'campus_ig') AND e.scope_org_id = ?";
/// Everything but drafts.
pub const NOT_DRAFT: &str = "e.status <> 'draft'";
/// DRF's text for a date it cannot read.
pub const BAD_DATE: &str = "Date has wrong format. Use one of these formats instead: YYYY-MM-DD.";

/// The event list: Django's sort map, the event id as tiebreak and default order.
pub const EVENTS: List<'static> = List {
    count_from: "FROM events e",
    select: "SELECT e.id, e.title, e.status, e.scope, e.organiser_type, e.start_datetime, e.end_datetime, e.venue_type,
                    e.venue_city, CAST(e.interest_count AS SIGNED) AS interest_count, e.cover_image,
                    CAST(e.tags AS CHAR) AS tags
               FROM events e",
    sort: SortMap(&[("start_datetime", &["e.start_datetime"]), ("interest_count", &["e.interest_count"])]),
    tiebreak: "e.id",
    default_order: "e.id",
};

/// A query value Django reads with `if value := params.get(key)`: the last one, when not empty.
fn param(raw: Option<&str>, key: &str) -> Option<String> {
    query_last(raw, key).filter(|v| !v.is_empty())
}

/// The list's filter for college `org` and the query `raw`.
///
/// ```
/// use campus::activity::events::{NOT_DRAFT, filter};
/// let w = filter("org", Some("scope=campus&date_to=2026-01-31")).unwrap();
/// assert!(w.sql().contains(NOT_DRAFT) && w.sql().contains("e.scope = ?"));
/// assert!(w.sql().ends_with("e.start_datetime < ?"));
/// assert!(filter("org", Some("date_from=31-01-2026")).is_err());
/// ```
///
/// # Errors
/// 400 [`BAD_DATE`] for a date that is not `YYYY-MM-DD`.
pub fn filter(org: &str, raw: Option<&str>) -> ApiResult<Where> {
    let mut w = Where::default();
    w.and(LIVE, [Arg::Str(org.to_owned())]);
    match param(raw, "status") {
        Some(status) => w.and("e.status = ?", [Arg::Str(status)]),
        None => w.and(NOT_DRAFT, []),
    };
    if let Some(scope) = param(raw, "scope") {
        w.and("e.scope = ?", [Arg::Str(scope)]);
    }
    if let Some(kind) = param(raw, "event_type") {
        w.and("e.event_type = ?", [Arg::Str(kind)]);
    }
    let date = |key| param(raw, key).map(|d| parse_date(&d).ok_or_else(|| ApiError::bad(BAD_DATE))).transpose();
    if let Some(from) = date("date_from")? {
        w.and("e.start_datetime >= ?", [Arg::Date(from)]);
    }
    if let Some(to) = date("date_to")? {
        let next = to.checked_add_days(Days::new(1)).unwrap_or(to);
        w.and("e.start_datetime < ?", [Arg::Date(next)]);
    }
    w.search(&["e.title"], PageQuery::parse(raw).search.as_deref());
    Ok(w)
}

#[derive(Debug, FromRow)]
struct Row {
    id: String,
    title: String,
    status: String,
    scope: String,
    organiser_type: String,
    start_datetime: NaiveDateTime,
    end_datetime: NaiveDateTime,
    venue_type: String,
    venue_city: Option<String>,
    interest_count: i64,
    cover_image: Option<String>,
    tags: Option<String>,
}

/// `tags` as Django's `JSONField` reads it (null when unset or unreadable).
fn tags(text: Option<&str>) -> Value {
    text.and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null)
}

/// One event as the list answers it (`CampusEventListSerializer`; `cover_image` as stored).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    id: String,
    title: String,
    status: String,
    scope: String,
    organiser_type: String,
    start_datetime: String,
    end_datetime: String,
    venue_type: String,
    venue_city: Option<String>,
    interest_count: i64,
    cover_image: Option<String>,
    tags: Value,
}

impl From<Row> for Item {
    fn from(r: Row) -> Self {
        Self {
            tags: tags(r.tags.as_deref()),
            id: r.id,
            title: r.title,
            status: r.status,
            scope: r.scope,
            organiser_type: r.organiser_type,
            start_datetime: drf_datetime(r.start_datetime),
            end_datetime: drf_datetime(r.end_datetime),
            venue_type: r.venue_type,
            venue_city: r.venue_city,
            interest_count: r.interest_count,
            cover_image: r.cover_image,
        }
    }
}

/// `GET events/`.
///
/// # Errors
/// The gate's refusal, a bad date, or a failed query.
pub async fn list(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Has).await?;
    let w = filter(&org, raw.as_deref())?;
    let page = EVENTS.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let items: Vec<Item> = page.rows.into_iter().map(Item::from).collect();
    Ok(paged::respond(&items, &page.pagination))
}

/// Each string tag with the number of events carrying it, most used first, ties in first-seen order
/// (`Counter.most_common`); a tag repeated inside one event counts each time, as `Counter.update` counted it.
///
/// ```
/// use campus::activity::events::ranked;
/// use serde_json::json;
/// let lists = [json!(["ai", "web"]), json!(null), json!(["web"]), json!({"x": 1})];
/// assert_eq!(ranked(lists.iter()), [("web".to_owned(), 2), ("ai".to_owned(), 1)]);
/// ```
pub fn ranked<'a>(lists: impl Iterator<Item = &'a Value>) -> Vec<(String, u64)> {
    let mut counts: Vec<(String, u64)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for tag in lists.filter_map(Value::as_array).flatten().filter_map(Value::as_str) {
        if let Some(&i) = at.get(tag) {
            counts[i].1 += 1;
        } else {
            at.insert(tag.to_owned(), counts.len());
            counts.push((tag.to_owned(), 1));
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    counts
}

/// `GET events/distribution/`.
///
/// # Errors
/// The gate's refusal, or a failed query.
pub async fn distribution(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let org = staff::read(&st, &user, NoCollege::Has).await?;
    let sql = format!("SELECT CAST(e.tags AS CHAR) FROM events e WHERE {LIVE} AND {NOT_DRAFT} ORDER BY e.id");
    let args = [Arg::Str(org)];
    let rows: Vec<Option<String>> =
        bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), &args).fetch_all(&st.core.pool).await?;
    let lists: Vec<Value> = rows.iter().map(|t| tags(t.as_deref())).collect();
    let data: Vec<Value> =
        ranked(lists.iter()).into_iter().map(|(tag, n)| json!({"tag": tag, "event_count": n})).collect();
    Ok(envelope::ok(&json!({"data": data})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_replaces_the_draft_rule() {
        let w = filter("org", Some("status=draft&status=published")).unwrap();
        assert!(!w.sql().contains(NOT_DRAFT));
        assert_eq!(w.args()[1], Arg::Str("published".into()));
        let w = filter("org", Some("status=&scope=")).unwrap();
        assert_eq!(w.sql(), format!("{LIVE} AND {NOT_DRAFT}"));
    }

    #[test]
    fn date_to_takes_the_whole_day() {
        let w = filter("org", Some("date_from=2026-01-05&date_to=2026-01-05&event_type=workshop")).unwrap();
        let day = |d| Arg::Date(parse_date(d).unwrap());
        assert_eq!(&w.args()[1..], [Arg::Str("workshop".into()), day("2026-01-05"), day("2026-01-06")]);
        assert!(filter("org", Some("date_to=2026-02-30")).is_err());
    }

    #[test]
    fn unreadable_tags_are_null() {
        assert_eq!(tags(Some("[\"a\"]")), json!(["a"]));
        assert_eq!(tags(Some("{")), Value::Null);
        assert_eq!(tags(None), Value::Null);
    }

    #[test]
    fn ties_keep_the_first_seen_tag_first() {
        let lists = [json!(["b", "a", "b"]), json!(["a", "c"])];
        assert_eq!(ranked(lists.iter()), [("b".into(), 2), ("a".into(), 2), ("c".into(), 1)]);
    }
}
