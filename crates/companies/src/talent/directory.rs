//! `GET mulearners/`: public learners, paged, with Django's filters.
//!
//! `min_karma`, `max_karma` and `level` must be whole numbers (400 with
//! [`crate::staff::BAD_NUMBER`] otherwise, W4-COM-7); `college` (a College's
//! title), `department` and `ig` (a group's name) match by contains;
//! `graduation_year`, `skill`, `achievement` and `task` match exactly. An
//! empty value is no filter. `search` matches the name and μID only.
//! `sortBy` takes `full_name`, `created_at` and `karma`; without it, names
//! in order, then by id (W4-COM-22: Django gave no order).

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::py;
use platform::search::like_contains;
use platform::sql::{Arg, Where};
use serde_json::Value;

use super::{Learner, PUBLIC, colleges, columns, joins, row};
use crate::CompaniesState;
use crate::staff::{NO_PROFILE, acting, bad_number};

/// Contains filters: `(parameter, term)`, each term one `?`.
const CONTAINS: [(&str, &str); 3] = [
    (
        "college",
        "EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
          WHERE l.user_id = u.id AND o.org_type = 'College' AND o.title LIKE ?)",
    ),
    (
        "department",
        "EXISTS (SELECT 1 FROM user_organization_link l JOIN department d ON d.id = l.department_id
          WHERE l.user_id = u.id AND d.title LIKE ?)",
    ),
    (
        "ig",
        "EXISTS (SELECT 1 FROM user_ig_link g JOIN interest_group i ON i.id = g.ig_id
          WHERE g.user_id = u.id AND i.name LIKE ?)",
    ),
];

/// Exact filters: `(parameter, term)`.
const EXACT: [(&str, &str); 4] = [
    (
        "graduation_year",
        "EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = u.id AND l.graduation_year = ?)",
    ),
    ("skill", "EXISTS (SELECT 1 FROM user_skill_progress p WHERE p.user_id = u.id AND p.skill_id = ?)"),
    ("achievement", "EXISTS (SELECT 1 FROM user_achievements_log a WHERE a.user_id = u.id AND a.achievement_id = ?)"),
    ("task", "EXISTS (SELECT 1 FROM karma_activity_log k WHERE k.user_id = u.id AND k.task_id = ?)"),
];

/// Number filters: `(parameter, term)`.
const NUMBERS: [(&str, &str); 3] = [
    ("min_karma", "COALESCE(w.karma, 0) >= ?"),
    ("max_karma", "COALESCE(w.karma, 0) <= ?"),
    ("level", "lv.level_order = ?"),
];

const LIST: List<'static> = List {
    count_from: concat!("FROM `user` u ", joins!()),
    select: concat!("SELECT ", columns!(), " FROM `user` u ", joins!()),
    sort: SortMap(&[("full_name", &["u.full_name"]), ("created_at", &["u.created_at"]), ("karma", &["w.karma"])]),
    tiebreak: "u.id",
    default_order: "u.full_name ASC, u.id ASC",
};

/// A whole number in a query value, saturated into `i64`.
///
/// ```
/// use companies::talent::directory::number;
/// assert_eq!(number(" +12 "), Some(12));
/// assert_eq!(number("1_000"), Some(1000));
/// assert_eq!(number("1.5"), None);
/// ```
pub fn number(text: &str) -> Option<i64> {
    py::int(text).map(|n| i64::try_from(n).unwrap_or(if n < 0 { i64::MIN } else { i64::MAX }))
}

/// The directory's `WHERE` for `raw`; 400 on a number that does not parse.
///
/// # Errors
/// [`bad_number`].
pub fn filter(raw: Option<&str>) -> Result<Where, ApiError> {
    let mut w = Where::default();
    w.and(platform::db::ACTIVE, []).and(PUBLIC, []);
    let given = |key: &str| query_last(raw, key).filter(|v| !v.is_empty());
    for (key, term) in NUMBERS {
        if let Some(v) = given(key) {
            w.and(term, [Arg::Int(number(&v).ok_or_else(bad_number)?)]);
        }
    }
    for (key, term) in CONTAINS {
        if let Some(v) = given(key) {
            w.and(term, [Arg::Str(like_contains(&v))]);
        }
    }
    for (key, term) in EXACT {
        if let Some(v) = given(key) {
            w.and(term, [Arg::Str(v)]);
        }
    }
    w.search(&["u.full_name", "u.muid"], PageQuery::parse(raw).search.as_deref());
    Ok(w)
}

/// `GET mulearners/`.
pub async fn list(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    acting(&st.core.pool, user.id(), raw, ApiError::coded(403, NO_PROFILE)).await?;
    let w = filter(raw)?;
    let page = LIST.fetch::<Learner>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let ids: Vec<&str> = page.rows.iter().map(|l| l.id.as_str()).collect();
    let mut conn = st.core.pool.acquire().await?;
    let all = colleges(&mut conn, &ids).await?;
    let data: Vec<Value> = page.rows.iter().map(|l| row(l, &all)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_bind_one_value_per_mark_and_skip_empty() {
        let w = filter(Some("min_karma=5&max_karma=&level=2&college=MEC&skill=s1&search=ann")).unwrap();
        assert_eq!(w.sql().matches('?').count(), w.args().len());
        assert_eq!(w.args()[0], Arg::Int(5));
        assert_eq!(w.args()[1], Arg::Int(2));
        assert_eq!(w.args()[2], Arg::Str("%MEC%".into()));
        assert!(!w.sql().contains("u.email"));
        assert!(w.sql().contains("u.full_name LIKE ? OR u.muid LIKE ?"));
    }

    #[test]
    fn bad_numbers_are_400() {
        for raw in ["min_karma=abc", "max_karma=1.5", "level=two"] {
            assert!(matches!(filter(Some(raw)), Err(ApiError::BadRequest { .. })), "{raw}");
        }
        assert!(filter(None).unwrap().sql().starts_with("COALESCE(u.suspended_at"));
    }

    #[test]
    fn every_filter_has_one_mark() {
        for (_, term) in CONTAINS.iter().chain(EXACT.iter()).chain(NUMBERS.iter()) {
            assert_eq!(term.matches('?').count(), 1, "{term}");
        }
    }
}
