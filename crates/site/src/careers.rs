//! `GET public/career-lab/ongoing/` and `public/career-lab/previous/`
//! (`career_lab_views.py::PublicOngoingHiringAPI`, `PublicPreviousHiringAPI`):
//! hiring posts whose last date is today or later (ongoing) or before today
//! (previous), today being the UTC date ([ADR 0026]), as `{data, pagination}`.
//!
//! Filters (`_apply_filters`): `status` (`ongoing` or `previous`, added to the
//! route's own rule), `organization`, `role`, `location`, `duration` and
//! `title` (contains), `min_vacancies` and `max_vacancies` (Python integers),
//! `lastdate_from`, `lastdate_to`, `posted_date_from` and `posted_date_to`
//! (`%Y-%m-%d`); a value that does not parse is ignored. `search` matches
//! role, organization, title or location. `sortBy` takes `lastdate`,
//! `posted_date`, `organization`, `role` or `created_at`. Without one, the
//! newest posting date comes first, then by id (W1-B14: Django had no
//! tiebreak, and read each post's creator and editor with a query each).
//!
//! `created_by` and `updated_by` are full names. A post with no creator (or
//! editor) leaves that key out, as DRF's `ReadOnlyField` does.
//!
//! [ADR 0026]: ../../../docs/adr/0026-days-and-months-stay-utc.md

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime, Utc};
use platform::bind_args;
use platform::envelope::{self, ApiResult};
use platform::pagination::{PageQuery, SortMap, page_window, py_int, query_last, sort_by};
use platform::search::like_contains;
use platform::sql::Arg;
use platform::time::{drf_datetime, strptime_ymd};
use serde_json::{Map, Value, json};

use crate::SiteState;

/// `SORT_FIELDS`.
pub const SORT: SortMap = SortMap(&[
    ("lastdate", &["h.lastdate"]),
    ("posted_date", &["h.posted_date"]),
    ("organization", &["h.organization"]),
    ("role", &["h.role"]),
    ("created_at", &["h.created_at"]),
]);

/// Which list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    /// Last date today or later.
    Ongoing,
    /// Last date before today.
    Previous,
}

#[derive(sqlx::FromRow)]
struct HiringRow {
    id: String,
    posted_date: Option<NaiveDate>,
    role: String,
    organization: String,
    title: Option<String>,
    location: Option<String>,
    lastdate: NaiveDate,
    applylink: Option<String>,
    jdlink: Option<String>,
    duration: Option<String>,
    remuneration: Option<String>,
    vacancies: Option<u32>,
    extracontent: Option<String>,
    created_by_id: Option<String>,
    created_by: Option<String>,
    created_at: NaiveDateTime,
    updated_by_id: Option<String>,
    updated_by: Option<String>,
    updated_at: NaiveDateTime,
}

const SELECT: &str = "SELECT h.id, h.posted_date, h.role, h.organization, h.title, h.location, h.lastdate, h.applylink,
    h.jdlink, h.duration, h.remuneration, h.vacancies, h.extracontent, h.created_by_id, cu.full_name AS created_by,
    h.created_at, h.updated_by_id, uu.full_name AS updated_by, h.updated_at
FROM hiring h LEFT JOIN `user` cu ON cu.id = h.created_by_id LEFT JOIN `user` uu ON uu.id = h.updated_by_id";

/// The `WHERE` terms for a list on `today`, binding into `args`.
pub fn conditions(period: Period, raw: Option<&str>, today: NaiveDate, args: &mut Vec<Arg>) -> Vec<String> {
    let mut terms = Vec::new();
    let mut term = |sql: &str, arg: Arg, args: &mut Vec<Arg>| {
        terms.push(sql.to_owned());
        args.push(arg);
    };
    let rule = match period {
        Period::Ongoing => "h.lastdate >= ?",
        Period::Previous => "h.lastdate < ?",
    };
    term(rule, Arg::Date(today), args);
    match query_last(raw, "status").as_deref() {
        Some("ongoing") => term("h.lastdate >= ?", Arg::Date(today), args),
        Some("previous") => term("h.lastdate < ?", Arg::Date(today), args),
        _ => {}
    }
    for column in ["organization", "role", "location", "duration", "title"] {
        if let Some(v) = query_last(raw, column).filter(|v| !v.is_empty()) {
            term(&format!("h.{column} LIKE ?"), Arg::Str(like_contains(&v)), args);
        }
    }
    for (key, sql) in [("min_vacancies", "h.vacancies >= ?"), ("max_vacancies", "h.vacancies <= ?")] {
        if let Some(n) = query_last(raw, key).as_deref().and_then(py_int) {
            let n = i64::try_from(n).unwrap_or(if n < 0 { i64::MIN } else { i64::MAX });
            term(sql, Arg::Int(n), args);
        }
    }
    for (key, sql) in [
        ("lastdate_from", "h.lastdate >= ?"),
        ("lastdate_to", "h.lastdate <= ?"),
        ("posted_date_from", "h.posted_date >= ?"),
        ("posted_date_to", "h.posted_date <= ?"),
    ] {
        if let Some(d) = query_last(raw, key).as_deref().and_then(strptime_ymd) {
            term(sql, Arg::Date(d), args);
        }
    }
    if let Some(search) = PageQuery::parse(raw).search {
        let like = like_contains(&search);
        terms.push("(h.role LIKE ? OR h.organization LIKE ? OR h.title LIKE ? OR h.location LIKE ?)".to_owned());
        args.extend(std::iter::repeat_n(Arg::Str(like), 4));
    }
    terms
}

fn date(d: Option<NaiveDate>) -> Value {
    d.map_or(Value::Null, |d| Value::from(d.to_string()))
}

fn item(h: &HiringRow, period: Period) -> Value {
    let mut m = Map::new();
    let mut put = |k: &str, v: Value| {
        m.insert(k.to_owned(), v);
    };
    put("id", json!(h.id));
    if period == Period::Ongoing {
        put("posted_date", date(h.posted_date));
    }
    put("role", json!(h.role));
    put("organization", json!(h.organization));
    put("title", json!(h.title));
    put("location", json!(h.location));
    put("lastdate", date(Some(h.lastdate)));
    if period == Period::Ongoing {
        put("applylink", json!(h.applylink));
        put("jdlink", json!(h.jdlink));
        put("duration", json!(h.duration));
        put("remuneration", json!(h.remuneration));
        put("vacancies", json!(h.vacancies));
    } else {
        put("remuneration", json!(h.remuneration));
        put("vacancies", json!(h.vacancies));
        put("duration", json!(h.duration));
        put("extracontent", json!(h.extracontent));
    }
    if h.created_by_id.is_some() {
        put("created_by", json!(h.created_by));
    }
    put("created_at", json!(drf_datetime(h.created_at)));
    if h.updated_by_id.is_some() {
        put("updated_by", json!(h.updated_by));
    }
    put("updated_at", json!(drf_datetime(h.updated_at)));
    Value::Object(m)
}

async fn page(st: &SiteState, raw: Option<&str>, period: Period) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let mut args = Vec::new();
    let filter = conditions(period, raw, Utc::now().date_naive(), &mut args).join(" AND ");
    let sql = format!("SELECT COUNT(*) FROM hiring h WHERE {filter}");
    let count: i64 = bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), &args).fetch_one(pool).await?;
    let (range, pagination) = page_window(usize::try_from(count).unwrap_or(0), &PageQuery::parse(raw));
    let rows: Vec<HiringRow> = if range.is_empty() {
        Vec::new()
    } else {
        let order = SORT
            .order_by(sort_by(raw).as_deref(), Some("h.id"))
            .unwrap_or_else(|| "h.posted_date DESC, h.id ASC".to_owned());
        let sql = format!("{SELECT} WHERE {filter} ORDER BY {order} LIMIT ? OFFSET ?");
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), &args)
            .bind(range.len() as u64)
            .bind(range.start as u64)
            .fetch_all(pool)
            .await?
    };
    let data: Vec<Value> = rows.iter().map(|h| item(h, period)).collect();
    Ok(envelope::ok(&json!({ "data": data, "pagination": pagination })))
}

/// `GET public/career-lab/ongoing/`.
pub async fn ongoing(State(st): State<SiteState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    page(&st, raw.as_deref(), Period::Ongoing).await
}

/// `GET public/career-lab/previous/`.
pub async fn previous(State(st): State<SiteState>, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    page(&st, raw.as_deref(), Period::Previous).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()
    }

    #[test]
    fn filters_bind_one_value_per_mark() {
        let raw = "status=previous&role=dev&min_vacancies=+2&max_vacancies=x&lastdate_from=2026-1-5&posted_date_to=2026-02-30&search=a%25b";
        let mut args = Vec::new();
        let terms = conditions(Period::Ongoing, Some(raw), day(), &mut args);
        assert_eq!(
            terms,
            [
                "h.lastdate >= ?",
                "h.lastdate < ?",
                "h.role LIKE ?",
                "h.vacancies >= ?",
                "h.lastdate >= ?",
                "(h.role LIKE ? OR h.organization LIKE ? OR h.title LIKE ? OR h.location LIKE ?)",
            ]
        );
        assert_eq!(args[3], Arg::Int(2));
        assert_eq!(args[5], Arg::Str("%a\\%b%".into()));
        assert_eq!(terms.join(" ").matches('?').count(), args.len());
    }

    proptest! {
        /// Whatever the query string, every `?` has exactly one bound value.
        #[test]
        fn marks_match_args(raw in "[a-z_=&%0-9-]{0,80}", ongoing in any::<bool>()) {
            let period = if ongoing { Period::Ongoing } else { Period::Previous };
            let mut args = Vec::new();
            let terms = conditions(period, Some(&raw), day(), &mut args);
            prop_assert_eq!(terms.join(" ").matches('?').count(), args.len());
        }
    }
}
