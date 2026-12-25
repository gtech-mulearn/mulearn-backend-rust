//! A company's impact and collaboration figures (Django
//! `build_impact_summary`, feedback_views.py:170-250, and
//! `PublicCompanyProfileSerializer.get_collaboration_summary`).
//!
//! Each figure is one grouped query instead of Django's id lists held in
//! memory. Task completers and distributed karma count approved karma only
//! (W4-COM-14). The impact report route of part 2 reuses [`summary`].

use serde_json::{Value, json};
use sqlx::MySqlConnection;

/// Python's `round(x, 2)` (ties to even on the decimal text).
///
/// ```
/// assert_eq!(companies::impact::round2(10.0 / 3.0), 3.33);
/// assert_eq!(companies::impact::round2(4.0), 4.0);
/// ```
pub fn round2(x: f64) -> f64 {
    format!("{x:.2}").parse().unwrap_or(x)
}

/// The learners of each surface, for one company (`?` = company id ×2,
/// then the organisation id ×2).
const PEOPLE: &str = "
    SELECT a.user_id AS u, 'job' AS src FROM user_job_application a
      JOIN company_jobs j ON j.id = a.job_id WHERE j.company_id = ? AND j.is_deleted = 0
    UNION ALL
    SELECT k.user_id, 'task' FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
     WHERE t.submitted_by_company_id = ? AND t.is_deleted = 0 AND k.appraiser_approved = 1
    UNION ALL
    SELECT ec.entity_id, 'event' FROM events_connection ec JOIN events e ON e.id = ec.event_id
     WHERE e.organiser_type = 'company' AND e.organiser_org_id = ? AND ec.entity_type = 'user_ticket'
       AND ec.ticket_status = 'active'
    UNION ALL
    SELECT l.user_id, 'session' FROM mentorship_session_user_link l
      JOIN mentorship_session s ON s.id = l.session_id
     WHERE s.session_type = 'COMPANY_SESSION' AND s.entity_id = ? AND s.status = 'COMPLETED'
       AND l.participant_role = 'MENTEE'";

#[derive(sqlx::FromRow)]
struct Reach {
    total: i64,
    jobs: i64,
    tasks: i64,
    events: i64,
    sessions: i64,
}

#[derive(sqlx::FromRow)]
struct Signals {
    feedback_avg: Option<f64>,
    feedback_count: i64,
    session_avg: Option<f64>,
    session_count: i64,
    hires: i64,
    karma: i64,
}

/// `build_impact_summary` of company `id` named `name`, with organisation
/// `org_id` (events and sessions count only with one).
///
/// # Errors
/// A failed query.
pub async fn summary(conn: &mut MySqlConnection, id: &str, name: &str, org_id: Option<&str>) -> sqlx::Result<Value> {
    let org = org_id.unwrap_or("");
    let reach: Reach = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(DISTINCT u) AS total,
                COUNT(DISTINCT CASE WHEN src = 'job' THEN u END) AS jobs,
                COUNT(DISTINCT CASE WHEN src = 'task' THEN u END) AS tasks,
                COUNT(DISTINCT CASE WHEN src = 'event' THEN u END) AS events,
                COUNT(DISTINCT CASE WHEN src = 'session' THEN u END) AS sessions
           FROM ({PEOPLE}) x"
    )))
    .bind(id)
    .bind(id)
    .bind(org)
    .bind(org)
    .fetch_one(&mut *conn)
    .await?;
    let s: Signals = sqlx::query_as(
        "SELECT (SELECT CAST(AVG(rating) AS DOUBLE) FROM company_feedback WHERE company_id = ?) AS feedback_avg,
                (SELECT COUNT(*) FROM company_feedback WHERE company_id = ?) AS feedback_count,
                CAST(AVG(l.rating) AS DOUBLE) AS session_avg, COUNT(l.id) AS session_count,
                (SELECT COUNT(*) FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id
                  WHERE j.company_id = ? AND j.is_deleted = 0 AND a.status = 'Selected') AS hires,
                (SELECT CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) FROM karma_activity_log k
                   JOIN task_list t ON t.id = k.task_id
                  WHERE t.submitted_by_company_id = ? AND t.is_deleted = 0 AND k.appraiser_approved = 1) AS karma
           FROM mentorship_session_user_link l JOIN mentorship_session s ON s.id = l.session_id
          WHERE s.session_type = 'COMPANY_SESSION' AND s.entity_id = ? AND s.status = 'COMPLETED'
            AND l.participant_role = 'MENTEE' AND l.rating IS NOT NULL",
    )
    .bind(id)
    .bind(id)
    .bind(id)
    .bind(id)
    .bind(org)
    .fetch_one(&mut *conn)
    .await?;
    Ok(render(id, name, &reach, &s))
}

fn render(id: &str, name: &str, r: &Reach, s: &Signals) -> Value {
    let combined = s.feedback_count + s.session_count;
    let average = (combined > 0).then(|| {
        let weighted = s.feedback_avg.unwrap_or(0.0) * s.feedback_count as f64
            + s.session_avg.unwrap_or(0.0) * s.session_count as f64;
        round2(weighted / combined as f64)
    });
    let shown = |avg: Option<f64>| avg.filter(|a| *a != 0.0).map(round2);
    json!({
        "company": {"id": id, "name": name},
        "reach": {
            "total_learners_touched": r.total,
            "job_applicants": r.jobs,
            "task_completers": r.tasks,
            "event_attendees": r.events,
            "session_mentees": r.sessions,
        },
        "quality_signal": {
            "average_rating": average,
            "total_ratings": combined,
            "feedback_average_rating": shown(s.feedback_avg),
            "feedback_count": s.feedback_count,
            "session_average_rating": shown(s.session_avg),
            "session_rating_count": s.session_count,
        },
        "outcome_signal": {"hires": s.hires, "karma_distributed": s.karma},
    })
}

/// `collaboration_summary`: accepted collaborations, in all and by target.
///
/// # Errors
/// A failed query.
pub async fn collaborations(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Value> {
    let (total, campus, ig): (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), CAST(COALESCE(SUM(target_type = 'CAMPUS'), 0) AS SIGNED),
                CAST(COALESCE(SUM(target_type = 'IG'), 0) AS SIGNED)
           FROM company_collaboration WHERE company_id = ? AND status = 'ACCEPTED'",
    )
    .bind(id)
    .fetch_one(conn)
    .await?;
    Ok(json!({"total_partnerships": total, "campus_partnerships": campus, "ig_partnerships": ig}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratings_combine_weighted_by_count() {
        let r = Reach { total: 3, jobs: 2, tasks: 1, events: 0, sessions: 1 };
        let s = Signals {
            feedback_avg: Some(4.0),
            feedback_count: 2,
            session_avg: Some(5.0),
            session_count: 1,
            hires: 1,
            karma: 50,
        };
        let v = render("c", "C", &r, &s);
        assert_eq!(v["quality_signal"]["average_rating"], json!(4.33));
        assert_eq!(v["quality_signal"]["total_ratings"], json!(3));
        assert_eq!(v["quality_signal"]["feedback_average_rating"], json!(4.0));
        assert_eq!(v["reach"]["total_learners_touched"], json!(3));
        assert_eq!(v["outcome_signal"], json!({"hires": 1, "karma_distributed": 50}));
        let none =
            Signals { feedback_avg: None, feedback_count: 0, session_avg: None, session_count: 0, hires: 0, karma: 0 };
        let v = render("c", "C", &r, &none);
        assert_eq!(v["quality_signal"]["average_rating"], Value::Null);
        assert_eq!(v["quality_signal"]["session_average_rating"], Value::Null);
    }
}
