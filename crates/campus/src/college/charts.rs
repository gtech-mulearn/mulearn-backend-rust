//! The campus charts: `GET campus-list/` (`CampusListAPI`), `GET student-level/[<org_id>/]`
//! (`CampusStudentInEachLevelAPI`) and `GET weekly-karma/[<org_id>/]` (`WeeklyKarmaAPI`), in
//! `api/dashboard/campus/campus_views.py`.
//!
//! - The campus list pages every College, searched by title and code, sorted by `title` or `code` (then
//!   id), by id otherwise.
//! - The level chart is every level with the college's members at it, ordered by `level_order`
//!   ([`crate::region::levels::counts`]; Django counted unverified links' users and sent levels in table
//!   order: W3-ZD-4, W3-ZD-7).
//! - The week chart is `{college_name, "YYYY-MM-DD": karma}` for the last seven UTC days, today first:
//!   the members' approved karma, in one grouped query.
//!
//! Without `<org_id>` both charts read the caller's college (400 "User have no organization"); with it,
//! any College (400 "College not found"), for any logged-in caller, as in Django.

use std::collections::HashMap;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::{Duration, NaiveDate, Utc};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::Where;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, MySqlPool};

use super::{NO_COLLEGE, college_named, own_college};
use crate::CampusState;
use crate::region::levels;
use crate::scope::Scope;

/// The campus list.
pub const CAMPUSES: List<'static> = List {
    count_from: "FROM organization mo",
    select: "SELECT mo.id, mo.title, mo.code FROM organization mo",
    sort: SortMap(&[("title", &["mo.title"]), ("code", &["mo.code"])]),
    tiebreak: "mo.id",
    default_order: "mo.id",
};

/// One College of the list.
#[derive(Debug, Clone, PartialEq, Eq, FromRow, Serialize)]
pub struct Listed {
    /// `organization.id`.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its code.
    pub code: String,
}

/// The colleges, searched by title and code.
///
/// ```
/// use campus::college::charts::filter;
/// assert_eq!(filter(None).sql(), "mo.org_type = 'College'");
/// assert_eq!(filter(Some("x")).sql(), "mo.org_type = 'College' AND (mo.title LIKE ? OR mo.code LIKE ?)");
/// ```
pub fn filter(search: Option<&str>) -> Where {
    let mut w = Scope::Platform.colleges();
    w.search(&["mo.title", "mo.code"], search);
    w
}

/// `GET campus-list/`.
pub async fn campuses(State(st): State<CampusState>, _user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let w = filter(PageQuery::parse(raw.as_deref()).search.as_deref());
    let page = CAMPUSES.fetch::<Listed>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    Ok(paged::respond(&page.rows, &page.pagination))
}

/// The level chart of `college`: `[{level, students}]`.
///
/// # Errors
/// A failed query.
pub async fn level_chart(pool: &MySqlPool, college: &str) -> sqlx::Result<Vec<Value>> {
    let counts = levels::counts(pool, &Scope::College(college.to_owned())).await?;
    Ok(counts.iter().map(|c| json!({ "level": c.level_order, "students": c.students_count })).collect())
}

/// `GET student-level/`.
pub async fn own_levels(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let college = own_college(&st, &user).await?;
    Ok(envelope::ok(&level_chart(&st.core.pool, &college).await?))
}

/// `GET student-level/<org_id>/`.
pub async fn levels(State(st): State<CampusState>, _user: AuthUser, Path(org_id): Path<String>) -> ApiResult<Response> {
    let college = college_named(&st, &org_id, NO_COLLEGE).await?;
    Ok(envelope::ok(&level_chart(&st.core.pool, &college).await?))
}

/// The seven days of the week chart, today first.
///
/// ```
/// use campus::college::charts::days;
/// let today = chrono::NaiveDate::from_ymd_opt(2027, 1, 3).unwrap();
/// let names: Vec<String> = days(today).iter().map(ToString::to_string).collect();
/// assert_eq!(names, ["2027-01-03", "2027-01-02", "2027-01-01", "2026-12-31", "2026-12-30", "2026-12-29", "2026-12-28"]);
/// ```
pub fn days(today: NaiveDate) -> [NaiveDate; 7] {
    std::array::from_fn(|i| today - Duration::days(i as i64))
}

/// `{college_name, "<day>": karma, …}` for `days`, 0 for a day without karma.
///
/// ```
/// use std::collections::HashMap;
/// use campus::college::charts::{days, week_body};
/// let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
/// let body = week_body("W3ZD C1", &days(today), &HashMap::from([(today, 30)]));
/// assert_eq!(
///     serde_json::Value::Object(body).to_string(),
///     r#"{"college_name":"W3ZD C1","2026-12-25":30,"2026-12-24":0,"2026-12-23":0,"2026-12-22":0,"2026-12-21":0,"2026-12-20":0,"2026-12-19":0}"#
/// );
/// ```
pub fn week_body<S: std::hash::BuildHasher>(
    title: &str,
    days: &[NaiveDate],
    karma: &HashMap<NaiveDate, i64, S>,
) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("college_name".into(), json!(title));
    for day in days {
        m.insert(day.to_string(), json!(karma.get(day).copied().unwrap_or(0)));
    }
    m
}

/// The week query, with `{}` for the member filter: the window's start and end are bound first.
pub const WEEK: &str = "SELECT DATE(k.created_at) AS day, CAST(SUM(k.karma) AS SIGNED) AS karma \
     FROM karma_activity_log k JOIN `user` u ON u.id = k.user_id \
     WHERE k.appraiser_approved = 1 AND k.created_at >= ? AND k.created_at < ? AND ";

/// The week chart of `college` ending `today` (UTC).
///
/// # Errors
/// A failed query.
pub async fn week_chart(pool: &MySqlPool, college: &str, today: NaiveDate) -> sqlx::Result<Map<String, Value>> {
    let days = days(today);
    let start = days[6].and_hms_opt(0, 0, 0).unwrap_or_default();
    let end = (today + Duration::days(1)).and_hms_opt(0, 0, 0).unwrap_or_default();
    let members = Scope::College(college.to_owned()).members();
    let sql = format!("{WEEK}{} GROUP BY DATE(k.created_at)", members.sql());
    let q = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(start).bind(end);
    let rows: Vec<(NaiveDate, i64)> = platform::bind_args!(q, members.args().iter().cloned()).fetch_all(pool).await?;
    let title: String =
        sqlx::query_scalar("SELECT title FROM organization WHERE id = ?").bind(college).fetch_one(pool).await?;
    Ok(week_body(&title, &days, &rows.into_iter().collect::<HashMap<_, _>>()))
}

/// `GET weekly-karma/`.
pub async fn own_week(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let college = own_college(&st, &user).await?;
    Ok(envelope::ok(&week_chart(&st.core.pool, &college, Utc::now().date_naive()).await?))
}

/// `GET weekly-karma/<org_id>/`.
pub async fn week(State(st): State<CampusState>, _user: AuthUser, Path(org_id): Path<String>) -> ApiResult<Response> {
    let college = college_named(&st, &org_id, NO_COLLEGE).await?;
    Ok(envelope::ok(&week_chart(&st.core.pool, &college, Utc::now().date_naive()).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_sorts_by_title_or_code_then_id() {
        assert_eq!(CAMPUSES.order(Some("sortBy=-title")), "mo.title DESC, mo.id ASC");
        assert_eq!(CAMPUSES.order(Some("sortBy=code")), "mo.code ASC, mo.id ASC");
        assert_eq!(CAMPUSES.order(Some("sortBy=district")), "mo.id");
    }

    #[test]
    fn the_week_is_seven_days_back_from_today() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let d = days(today);
        assert_eq!((d[0], d[1].to_string(), d[6].to_string()), (today, "2026-02-28".into(), "2026-02-23".into()));
        assert_eq!(WEEK.matches('?').count(), 2);
        assert!(WEEK.ends_with("AND "));
    }
}
