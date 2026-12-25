//! `GET analytics/gigs/` and `GET analytics/tasks/` (Django
//! `CompanyGigAnalyticsAPI`, `CompanyTaskAnalyticsAPI`).
//!
//! Gigs are the company's `Gig` postings that are not deleted, with the
//! application funnel of every status. Tasks are the tasks it submitted that
//! are not deleted (a mentor's draft is not submitted, owner ruling Q1);
//! completions and karma count approved logs only (W4-COM-14), and the
//! satisfaction figure is the task feedback's average.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiResult, ok};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::{actor, funnel, rate};
use crate::CompaniesState;
use crate::impact::round2;

/// The application statuses Django's gig funnel starts with.
pub const APPLICATION_KEYS: [&str; 6] = ["Pending", "In-Review", "Shortlisted", "Interview", "Selected", "Rejected"];
/// The approval statuses Django's task funnel starts with.
pub const APPROVAL_KEYS: [&str; 4] = ["approved", "pending", "rejected", "changes_requested"];

#[derive(sqlx::FromRow)]
struct Gigs {
    total: i64,
    active: i64,
    closed: i64,
    rate: Option<f64>,
}

async fn grouped(conn: &mut MySqlConnection, sql: &str, company: &str) -> sqlx::Result<Vec<(String, i64)>> {
    sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned())).bind(company).fetch_all(conn).await
}

/// `GET analytics/gigs/`.
pub async fn gigs(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let a = actor(&st.core.pool, user.id(), raw.as_deref()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let g: Gigs = sqlx::query_as(
        "SELECT COUNT(*) AS total, CAST(COALESCE(SUM(status = 'Active'), 0) AS SIGNED) AS active,
                CAST(COALESCE(SUM(status = 'Closed'), 0) AS SIGNED) AS closed, CAST(AVG(hourly_rate) AS DOUBLE) AS rate
           FROM company_jobs WHERE company_id = ? AND job_type = 'Gig' AND is_deleted = 0",
    )
    .bind(&a.company.id)
    .fetch_one(&mut *conn)
    .await?;
    let counts = grouped(
        &mut conn,
        "SELECT CAST(a.status AS CHAR), COUNT(*) FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id
          WHERE j.company_id = ? AND j.job_type = 'Gig' AND j.is_deleted = 0
          GROUP BY a.status ORDER BY MIN(a.status)",
        &a.company.id,
    )
    .await?;
    let total: i64 = counts.iter().map(|(_, n)| n).sum();
    let selected = counts.iter().find(|(s, _)| s == "Selected").map_or(0, |(_, n)| *n);
    Ok(ok(&json!({
        "total_gigs_posted": g.total,
        "active_gigs": g.active,
        "closed_gigs": g.closed,
        "average_hourly_rate": round2(g.rate.unwrap_or(0.0)),
        "application_funnel": Value::Object(funnel(total, &APPLICATION_KEYS, &counts)),
        "conversion_rate": rate(selected, total),
    })))
}

#[derive(sqlx::FromRow)]
struct Done {
    completions: i64,
    karma: i64,
    rating: Option<f64>,
    ratings: i64,
}

/// `GET analytics/tasks/`.
pub async fn tasks(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let a = actor(&st.core.pool, user.id(), raw.as_deref()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let counts = grouped(
        &mut conn,
        "SELECT approval_status, COUNT(*) FROM task_list
          WHERE submitted_by_company_id = ? AND is_deleted = 0 AND approval_status <> 'draft'
          GROUP BY approval_status ORDER BY MIN(approval_status)",
        &a.company.id,
    )
    .await?;
    let d: Done = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
                  WHERE t.submitted_by_company_id = ? AND t.is_deleted = 0 AND k.appraiser_approved = 1) AS completions,
                (SELECT CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
                  WHERE t.submitted_by_company_id = ? AND t.is_deleted = 0 AND k.appraiser_approved = 1) AS karma,
                CAST(AVG(f.rating) AS DOUBLE) AS rating, COUNT(f.id) AS ratings
           FROM company_feedback f WHERE f.company_id = ? AND f.interaction_type = 'TASK'",
    )
    .bind(&a.company.id)
    .bind(&a.company.id)
    .bind(&a.company.id)
    .fetch_one(&mut *conn)
    .await?;
    let total: i64 = counts.iter().map(|(_, n)| n).sum();
    let approved = counts.iter().find(|(s, _)| s == "approved").map_or(0, |(_, n)| *n);
    Ok(ok(&json!({
        "total_tasks_submitted": total,
        "approval_funnel": Value::Object(funnel(total, &APPROVAL_KEYS, &counts)),
        "total_completions": d.completions,
        "completion_rate": rate(d.completions, approved),
        "karma_distributed": d.karma,
        "learner_satisfaction": {
            "average_rating": d.rating.filter(|r| *r != 0.0).map(round2),
            "rating_count": d.ratings,
        },
    })))
}
