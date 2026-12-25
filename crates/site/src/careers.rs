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
//! The career lab's staff list (`crates/career_lab`) reads the same rows
//! with [`Period::All`]: no period rule, and every `HiringSerializer` field.
//!
//! [ADR 0026]: ../../../docs/adr/0026-days-and-months-stay-utc.md

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDate, NaiveDateTime, Utc};
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::py;
use platform::search::like_contains;
use platform::sql::{Arg, Where};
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
    /// Every post, with every field (`HiringSerializer`).
    All,
}

/// A hiring post with its creator's and editor's names.
#[derive(Debug, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct HiringRow {
    pub id: String,
    pub posted_date: Option<NaiveDate>,
    pub role: String,
    pub organization: String,
    pub title: Option<String>,
    pub location: Option<String>,
    pub lastdate: NaiveDate,
    pub applylink: Option<String>,
    pub jdlink: Option<String>,
    pub duration: Option<String>,
    pub remuneration: Option<String>,
    pub vacancies: Option<u32>,
    pub extracontent: Option<String>,
    pub created_by_id: Option<String>,
    pub created_by: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_by_id: Option<String>,
    pub updated_by: Option<String>,
    pub updated_at: NaiveDateTime,
}

/// The columns of a [`HiringRow`] and their joins.
pub const SELECT: &str =
    "SELECT h.id, h.posted_date, h.role, h.organization, h.title, h.location, h.lastdate, h.applylink,
    h.jdlink, h.duration, h.remuneration, h.vacancies, h.extracontent, h.created_by_id, cu.full_name AS created_by,
    h.created_at, h.updated_by_id, uu.full_name AS updated_by, h.updated_at
FROM hiring h LEFT JOIN `user` cu ON cu.id = h.created_by_id LEFT JOIN `user` uu ON uu.id = h.updated_by_id";

/// The paged list over `hiring`; newest posting first without `sortBy`.
pub const LIST: List<'static> = List {
    count_from: "FROM hiring h",
    select: SELECT,
    sort: SORT,
    tiebreak: "h.id",
    default_order: "h.posted_date DESC, h.id ASC",
};

/// The `WHERE` clause for a list on `today`: [`filters`] and `search`.
pub fn conditions(period: Period, raw: Option<&str>, today: NaiveDate) -> Where {
    let mut w = filters(period, raw, today);
    w.search(&["h.role", "h.organization", "h.title", "h.location"], PageQuery::parse(raw).search.as_deref());
    w
}

/// `_apply_filters` and the period's rule on `today`, without `search`
/// (the career lab's export reads these alone).
pub fn filters(period: Period, raw: Option<&str>, today: NaiveDate) -> Where {
    let mut w = Where::default();
    let rule = match period {
        Period::Ongoing => Some("h.lastdate >= ?"),
        Period::Previous => Some("h.lastdate < ?"),
        Period::All => None,
    };
    if let Some(rule) = rule {
        w.and(rule, [Arg::Date(today)]);
    }
    match query_last(raw, "status").as_deref() {
        Some("ongoing") => {
            w.and("h.lastdate >= ?", [Arg::Date(today)]);
        }
        Some("previous") => {
            w.and("h.lastdate < ?", [Arg::Date(today)]);
        }
        _ => {}
    }
    for column in ["organization", "role", "location", "duration", "title"] {
        if let Some(v) = query_last(raw, column).filter(|v| !v.is_empty()) {
            w.and(format!("h.{column} LIKE ?"), [Arg::Str(like_contains(&v))]);
        }
    }
    for (key, sql) in [("min_vacancies", "h.vacancies >= ?"), ("max_vacancies", "h.vacancies <= ?")] {
        if let Some(n) = query_last(raw, key).as_deref().and_then(py::int) {
            let n = i64::try_from(n).unwrap_or(if n < 0 { i64::MIN } else { i64::MAX });
            w.and(sql, [Arg::Int(n)]);
        }
    }
    for (key, sql) in [
        ("lastdate_from", "h.lastdate >= ?"),
        ("lastdate_to", "h.lastdate <= ?"),
        ("posted_date_from", "h.posted_date >= ?"),
        ("posted_date_to", "h.posted_date <= ?"),
    ] {
        if let Some(d) = query_last(raw, key).as_deref().and_then(strptime_ymd) {
            w.and(sql, [Arg::Date(d)]);
        }
    }
    w
}

fn date(d: Option<NaiveDate>) -> Value {
    d.map_or(Value::Null, |d| Value::from(d.to_string()))
}

/// `h` as the serializer of `period` writes it.
pub fn item(h: &HiringRow, period: Period) -> Value {
    let mut m = Map::new();
    let mut put = |k: &str, v: Value| {
        m.insert(k.to_owned(), v);
    };
    let full = period != Period::Previous;
    put("id", json!(h.id));
    if full {
        put("posted_date", date(h.posted_date));
    }
    put("role", json!(h.role));
    put("organization", json!(h.organization));
    put("title", json!(h.title));
    put("location", json!(h.location));
    put("lastdate", date(Some(h.lastdate)));
    if full {
        put("applylink", json!(h.applylink));
        put("jdlink", json!(h.jdlink));
        put("duration", json!(h.duration));
        put("remuneration", json!(h.remuneration));
        put("vacancies", json!(h.vacancies));
        if period == Period::All {
            put("extracontent", json!(h.extracontent));
        }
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
    let w = conditions(period, raw, Utc::now().date_naive());
    let page = LIST.fetch::<HiringRow>(pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(|h| item(h, period)).collect();
    Ok(paged::respond(&data, &page.pagination))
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
        let w = conditions(Period::Ongoing, Some(raw), day());
        let (terms, args) = (w.terms(), w.args());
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

    fn row(created_by: Option<&str>) -> HiringRow {
        let at = NaiveDateTime::default();
        HiringRow {
            id: "h1".into(),
            posted_date: Some(day()),
            role: "Dev".into(),
            organization: "Org".into(),
            title: None,
            location: None,
            lastdate: day(),
            applylink: None,
            jdlink: None,
            duration: None,
            remuneration: None,
            vacancies: Some(2),
            extracontent: Some("x".into()),
            created_by_id: created_by.map(|_| "u1".into()),
            created_by: created_by.map(Into::into),
            created_at: at,
            updated_by_id: None,
            updated_by: None,
            updated_at: at,
        }
    }

    #[test]
    fn every_post_has_every_field_in_the_serializers_order() {
        let v = item(&row(Some("Asha")), Period::All);
        let keys: Vec<&str> = v.as_object().map(|m| m.keys().map(String::as_str).collect()).unwrap_or_default();
        assert_eq!(
            keys,
            [
                "id",
                "posted_date",
                "role",
                "organization",
                "title",
                "location",
                "lastdate",
                "applylink",
                "jdlink",
                "duration",
                "remuneration",
                "vacancies",
                "extracontent",
                "created_by",
                "created_at",
                "updated_at",
            ]
        );
        let ongoing = item(&row(None), Period::Ongoing);
        assert!(ongoing.get("extracontent").is_none() && ongoing.get("created_by").is_none());
        let previous = item(&row(None), Period::Previous);
        assert!(previous.get("posted_date").is_none() && previous.get("extracontent").is_some());
    }

    #[test]
    fn filters_leave_out_the_search() {
        let w = filters(Period::All, Some("search=x&role=y"), day());
        assert_eq!(w.terms(), ["h.role LIKE ?"]);
    }

    #[test]
    fn every_post_has_no_period_rule() {
        assert_eq!(conditions(Period::All, None, day()).terms(), Vec::<String>::new());
        assert_eq!(conditions(Period::All, Some("status=ongoing"), day()).terms(), ["h.lastdate >= ?"]);
    }

    proptest! {
        /// Whatever the query string, every `?` has exactly one bound value.
        #[test]
        fn marks_match_args(raw in "[a-z_=&%0-9-]{0,80}", ongoing in any::<bool>()) {
            let period = if ongoing { Period::Ongoing } else { Period::Previous };
            let w = conditions(period, Some(&raw), day());
            prop_assert_eq!(w.terms().join(" ").matches('?').count(), w.args().len());
        }
    }
}
