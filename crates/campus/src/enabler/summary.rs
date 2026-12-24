//! `GET home-summary/` and `GET reports/`: Django's `EnablerHomeSummaryAPI` and `EnablerReportsAPI`, one
//! aggregate query each.
//!
//! The summary counts the caller's campuses, their students (the campuses' members, [`Scope::members`],
//! each person once, the caller left out: owner default E-Q3, W3-ENH-3) and those students' karma (each
//! wallet once, the caller's left out: W3-ENH-2).
//!
//! The report keeps Django's shape and numbers (the route has no client; owner default E-Q4 lists it for
//! retirement): `period` is `"30d"` though no window applies, `active_campuses` repeats `assigned_campuses`
//! and `at_risk_campuses` is 0 (W3-ENH-5). The follow-ups are the caller's own notes on their campuses,
//! `open` and `closed` compared in SQL as Django did; the campus rows come by title, then id (Django's were
//! unordered).

use axum::extract::State;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::sql::Arg;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::gate;
use crate::CampusState;
use crate::scope::{COLLEGES, Scope};

/// The home summary, in Django's key order.
#[derive(Debug, Clone, PartialEq, Eq, FromRow, Serialize)]
pub struct Summary {
    /// The caller's campuses.
    pub total_campuses: i64,
    /// Their members, each once, the caller left out.
    pub total_students: i64,
    /// Those members' karma; 0 without a wallet.
    pub total_karma: i64,
}

/// The summary query for `scope` and the values of its `?`, the `caller` left out of the students.
///
/// ```
/// use campus::enabler::summary::summary_sql;
/// use campus::scope::Scope;
/// use platform::sql::Arg;
/// let scope = Scope::Assigned("me".into());
/// let (sql, args) = summary_sql(&scope, "me");
/// assert!(sql.starts_with("SELECT (SELECT CAST(COUNT(*) AS SIGNED) FROM organization mo"));
/// assert!(sql.ends_with(&format!("WHERE {} AND u.id <> ?", scope.members().sql())));
/// assert_eq!(args, vec![Arg::Str("me".into()); 3]);
/// ```
pub fn summary_sql(scope: &Scope, caller: &str) -> (String, Vec<Arg>) {
    let colleges = scope.colleges();
    let members = scope.members();
    let sql = format!(
        "SELECT (SELECT CAST(COUNT(*) AS SIGNED) FROM {COLLEGES} WHERE {}) AS total_campuses, \
         CAST(COUNT(*) AS SIGNED) AS total_students, CAST(COALESCE(SUM(w.karma), 0) AS SIGNED) AS total_karma \
         FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id WHERE {} AND u.id <> ?",
        colleges.sql(),
        members.sql()
    );
    let args = colleges.args().iter().chain(members.args()).cloned().chain([Arg::Str(caller.to_owned())]).collect();
    (sql, args)
}

/// The [`Summary`] of `scope` for `caller`, in one query.
///
/// # Errors
/// A failed query.
pub async fn summary(pool: &MySqlPool, scope: &Scope, caller: &str) -> sqlx::Result<Summary> {
    let (sql, args) = summary_sql(scope, caller);
    platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), args).fetch_one(pool).await
}

/// `GET home-summary/`.
///
/// # Errors
/// The gate's refusals, or a failed query.
pub async fn home(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let scope = gate(&st, &user).await?;
    Ok(envelope::ok(&summary(&st.core.pool, &scope, user.id()).await?))
}

/// One campus of the report with the caller's follow-ups on it.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Followups {
    /// `organization.id`.
    pub campus_id: String,
    /// Its title.
    pub campus_name: String,
    /// The caller's notes on it with status `open`.
    pub pending: i64,
    /// The caller's notes on it with status `closed`.
    pub closed: i64,
}

/// The report query for `scope` (its `?` after the `caller`'s): every campus once, by title then id.
///
/// ```
/// use campus::enabler::summary::report_sql;
/// use campus::scope::Scope;
/// let sql = report_sql(&Scope::Assigned("me".into()));
/// assert!(sql.contains("LEFT JOIN enabler_campus_note n ON n.campus_id = mo.id AND n.enabler_id = ? WHERE "));
/// assert!(sql.ends_with("GROUP BY mo.id, mo.title ORDER BY mo.title, mo.id"));
/// ```
pub fn report_sql(scope: &Scope) -> String {
    format!(
        "SELECT mo.id AS campus_id, mo.title AS campus_name, \
         CAST(COALESCE(SUM(n.status = 'open'), 0) AS SIGNED) AS pending, \
         CAST(COALESCE(SUM(n.status = 'closed'), 0) AS SIGNED) AS closed \
         FROM {COLLEGES} LEFT JOIN enabler_campus_note n ON n.campus_id = mo.id AND n.enabler_id = ? \
         WHERE {} GROUP BY mo.id, mo.title ORDER BY mo.title, mo.id",
        scope.colleges().sql()
    )
}

/// The report's body, in Django's shape and key order.
///
/// ```
/// use campus::enabler::summary::{Followups, report};
/// let row = |id: &str, pending, closed| Followups { campus_id: id.into(), campus_name: id.into(), pending, closed };
/// let body = report(&[row("a", 2, 1), row("b", 0, 3)]);
/// assert_eq!(
///     body["summary"].to_string(),
///     r#"{"assigned_campuses":2,"active_campuses":2,"at_risk_campuses":0,"followups_closed":4,"followups_pending":2}"#
/// );
/// assert_eq!(body["campuses"][1].to_string(), r#"{"campus_id":"b","campus_name":"b","followups_pending":0}"#);
/// ```
pub fn report(rows: &[Followups]) -> Value {
    let assigned = rows.len();
    let closed: i64 = rows.iter().map(|r| r.closed).sum();
    let pending: i64 = rows.iter().map(|r| r.pending).sum();
    let campuses: Vec<Value> = rows
        .iter()
        .map(|r| json!({"campus_id": r.campus_id, "campus_name": r.campus_name, "followups_pending": r.pending}))
        .collect();
    json!({
        "period": "30d",
        "summary": {
            "assigned_campuses": assigned,
            "active_campuses": assigned,
            "at_risk_campuses": 0,
            "followups_closed": closed,
            "followups_pending": pending,
        },
        "campuses": campuses,
    })
}

/// `GET reports/`.
///
/// # Errors
/// The gate's refusals, or a failed query.
pub async fn reports(State(st): State<CampusState>, user: AuthUser) -> ApiResult<Response> {
    let scope = gate(&st, &user).await?;
    let colleges = scope.colleges();
    let args = [Arg::Str(user.id().to_owned())].into_iter().chain(colleges.args().iter().cloned());
    let rows: Vec<Followups> = platform::bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(report_sql(&scope))), args)
        .fetch_all(&st.core.pool)
        .await?;
    Ok(envelope::ok(&report(&rows)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_keeps_djangos_keys() {
        let s = Summary { total_campuses: 2, total_students: 5, total_karma: 0 };
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"total_campuses":2,"total_students":5,"total_karma":0}"#);
    }

    #[test]
    fn an_empty_report_has_no_campus() {
        let body = report(&[]);
        assert_eq!(body["period"], "30d");
        assert_eq!(body["summary"]["assigned_campuses"], 0);
        assert_eq!(body["campuses"], json!([]));
    }

    #[test]
    fn the_follow_ups_compare_their_status_in_sql() {
        let sql = report_sql(&Scope::Platform);
        assert!(sql.contains("SUM(n.status = 'open')") && sql.contains("SUM(n.status = 'closed')"), "{sql}");
    }
}
