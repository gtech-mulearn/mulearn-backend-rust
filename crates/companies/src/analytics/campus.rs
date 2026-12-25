//! `GET analytics/campus/` (Django `CompanyCampusAnalyticsAPIView`): the ten
//! colleges with the most applicants to the company's jobs, completers of
//! its tasks (approved karma, W4-COM-14) and attendees of its events, each
//! by the people's College memberships. Ties go to the lower college id.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiResult, ok};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::actor;
use crate::CompaniesState;

/// The people of each surface: `?` = the company id, or its organisation.
const SURFACES: [(&str, &str); 3] = [
    (
        "applicant_count",
        "SELECT a.user_id FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id
          WHERE j.company_id = ? AND j.is_deleted = 0",
    ),
    (
        "completer_count",
        "SELECT k.user_id FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
          WHERE t.submitted_by_company_id = ? AND t.is_deleted = 0 AND k.appraiser_approved = 1",
    ),
    (
        "attendee_count",
        "SELECT ec.entity_id FROM events_connection ec JOIN events e ON e.id = ec.event_id
          WHERE e.organiser_type = 'company' AND e.organiser_org_id = ? AND ec.entity_type = 'user_ticket'
            AND ec.ticket_status = 'active'",
    ),
];

#[derive(sqlx::FromRow)]
struct Top {
    campus_id: String,
    campus_name: String,
    n: i64,
}

/// The top ten colleges of the people `people` selects (`?` = `id`).
async fn top(conn: &mut MySqlConnection, people: &str, id: &str, key: &str) -> sqlx::Result<Vec<Value>> {
    let sql = format!(
        "SELECT l.org_id AS campus_id, o.title AS campus_name, COUNT(DISTINCT l.user_id) AS n
           FROM user_organization_link l JOIN organization o ON o.id = l.org_id
          WHERE o.org_type = 'College' AND l.user_id IN ({people})
          GROUP BY l.org_id, o.title ORDER BY n DESC, l.org_id LIMIT 10"
    );
    let rows: Vec<Top> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_all(conn).await?;
    Ok(rows.iter().map(|c| json!({"campus_id": c.campus_id, "campus_name": c.campus_name, key: c.n})).collect())
}

/// `GET analytics/campus/`.
pub async fn breakdown(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let a = actor(&st.core.pool, user.id(), raw.as_deref()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let [(jobs_key, jobs), (tasks_key, tasks), (events_key, events)] = SURFACES;
    let applicants = top(&mut conn, jobs, &a.company.id, jobs_key).await?;
    let completers = top(&mut conn, tasks, &a.company.id, tasks_key).await?;
    let attendees = match a.company.org_id.as_deref() {
        Some(org) => top(&mut conn, events, org, events_key).await?,
        None => Vec::new(),
    };
    Ok(ok(&json!({
        "job_applicants_by_campus": applicants,
        "task_completers_by_campus": completers,
        "event_attendees_by_campus": attendees,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_surface_takes_one_value() {
        for (key, sql) in SURFACES {
            assert_eq!(sql.matches('?').count(), 1, "{key}");
        }
        assert!(SURFACES[1].1.contains("appraiser_approved = 1"));
    }
}
