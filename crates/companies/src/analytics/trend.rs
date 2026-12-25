//! `GET analytics/campus/trend/` (Django `CompanyCampusTrendAPIView`): one
//! college's quarters, oldest first, ending with this quarter (UTC).
//!
//! `campus_id` is required and must be a College. `quarters` is a whole
//! number, 4 when it does not parse, held to 1..=20 (W4-COM-7: Django took
//! any size). Each quarter counts the college's members (any link) who
//! earned approved karma (W4-COM-14) and how much, those who applied to the
//! company's jobs, and the events the company's organisation created.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Datelike, NaiveDate, Utc};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::pagination::query_last;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::actor;
use crate::CompaniesState;
use crate::talent::directory::number;

/// Most quarters a trend shows.
pub const MAX_QUARTERS: i64 = 20;

/// The `quarters` asked for: 4 when missing or not a number, held to
/// `1..=MAX_QUARTERS`.
///
/// ```
/// use companies::analytics::trend::quarters;
/// assert_eq!((quarters(None), quarters(Some("x")), quarters(Some("0")), quarters(Some("999"))), (4, 4, 1, 20));
/// ```
pub fn quarters(asked: Option<&str>) -> i64 {
    asked.and_then(number).unwrap_or(4).clamp(1, MAX_QUARTERS)
}

/// The `(year, quarter)` of each of the last `n` quarters up to `today`'s,
/// oldest first.
///
/// ```
/// use chrono::NaiveDate;
/// use companies::analytics::trend::window;
/// let day = NaiveDate::from_ymd_opt(2026, 2, 10).unwrap();
/// assert_eq!(window(day, 3), [(2025, 3), (2025, 4), (2026, 1)]);
/// ```
pub fn window(today: NaiveDate, n: i64) -> Vec<(i32, u32)> {
    let now = i64::from(today.year()) * 4 + i64::from(today.month0() / 3);
    (0..n)
        .rev()
        .map(|back| {
            let q = now - back;
            (i32::try_from(q.div_euclid(4)).unwrap_or(0), u32::try_from(q.rem_euclid(4)).unwrap_or(0) + 1)
        })
        .collect()
}

#[derive(sqlx::FromRow)]
struct Bucket {
    y: i64,
    q: i64,
    a: i64,
    b: i64,
}

/// Grouped counts per quarter since `start` (`?` = the value, then start).
async fn buckets(conn: &mut MySqlConnection, sql: &str, value: &str, start: NaiveDate) -> sqlx::Result<Vec<Bucket>> {
    sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned())).bind(value).bind(start).fetch_all(conn).await
}

const KARMA: &str = "SELECT CAST(YEAR(k.created_at) AS SIGNED) AS y, CAST(QUARTER(k.created_at) AS SIGNED) AS q, COUNT(DISTINCT k.user_id) AS a,
    CAST(SUM(k.karma) AS SIGNED) AS b FROM karma_activity_log k
    WHERE k.user_id IN (SELECT l.user_id FROM user_organization_link l WHERE l.org_id = ?)
      AND k.created_at >= ? AND k.appraiser_approved = 1 GROUP BY y, q";

const APPLICANTS: &str = "SELECT CAST(YEAR(a.applied_at) AS SIGNED) AS y, CAST(QUARTER(a.applied_at) AS SIGNED) AS q, COUNT(DISTINCT a.user_id) AS a,
    CAST(0 AS SIGNED) AS b FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id
    WHERE j.company_id = ? AND j.is_deleted = 0 AND a.applied_at >= ?
      AND a.user_id IN (SELECT l.user_id FROM user_organization_link l WHERE l.org_id = ?) GROUP BY y, q";

const EVENTS: &str = "SELECT CAST(YEAR(e.created_at) AS SIGNED) AS y, CAST(QUARTER(e.created_at) AS SIGNED) AS q, COUNT(*) AS a, CAST(0 AS SIGNED) AS b FROM events e
    WHERE e.organiser_type = 'company' AND e.organiser_org_id = ? AND e.created_at >= ? GROUP BY y, q";

#[derive(sqlx::FromRow)]
struct Campus {
    id: String,
    title: String,
}

/// `GET analytics/campus/trend/`.
pub async fn trend(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let a = actor(&st.core.pool, user.id(), raw).await?;
    let campus_id = query_last(raw, "campus_id").filter(|c| !c.is_empty());
    let campus_id = campus_id.ok_or_else(|| ApiError::bad("campus_id query parameter is required."))?;
    let mut conn = st.core.pool.acquire().await?;
    let campus: Campus = sqlx::query_as("SELECT id, title FROM organization WHERE id = ? AND org_type = 'College'")
        .bind(&campus_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| ApiError::coded(404, "Campus organization not found."))?;
    let quarters = window(Utc::now().date_naive(), quarters(query_last(raw, "quarters").as_deref()));
    let (y, q) = quarters.first().copied().unwrap_or((1970, 1));
    let start = NaiveDate::from_ymd_opt(y, (q - 1) * 3 + 1, 1).unwrap_or_default();
    let karma = buckets(&mut conn, KARMA, &campus_id, start).await?;
    let applicants: Vec<Bucket> =
        sqlx::query_as(APPLICANTS).bind(&a.company.id).bind(start).bind(&campus_id).fetch_all(&mut *conn).await?;
    let events = match a.company.org_id.as_deref() {
        Some(org) => buckets(&mut conn, EVENTS, org, start).await?,
        None => Vec::new(),
    };
    let find = |rows: &[Bucket], y: i32, q: u32| {
        rows.iter().find(|b| b.y == i64::from(y) && b.q == i64::from(q)).map(|b| (b.a, b.b))
    };
    let trend: Vec<Value> = quarters
        .iter()
        .map(|&(y, q)| {
            let (learners, earned) = find(&karma, y, q).unwrap_or((0, 0));
            json!({
                "quarter": format!("Q{q} {y}"),
                "active_learners": learners,
                "job_applicants": find(&applicants, y, q).map_or(0, |b| b.0),
                "karma_earned": earned,
                "sessions_held": find(&events, y, q).map_or(0, |b| b.0),
            })
        })
        .collect();
    Ok(ok(&json!({"campus_id": campus.id, "campus_name": campus.title, "trend": trend})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_cross_years_and_end_now() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        let w = window(day, 5);
        assert_eq!(w, [(2025, 4), (2026, 1), (2026, 2), (2026, 3), (2026, 4)]);
        assert_eq!(window(day, 1), [(2026, 4)]);
        assert_eq!(quarters(Some(" 7 ")), 7);
        assert_eq!(quarters(Some("-3")), 1);
    }

    #[test]
    fn the_queries_bind_value_then_start() {
        for sql in [KARMA, EVENTS] {
            assert_eq!(sql.matches('?').count(), 2);
        }
        assert_eq!(APPLICANTS.matches('?').count(), 3);
        assert!(KARMA.contains("appraiser_approved = 1"));
    }
}
