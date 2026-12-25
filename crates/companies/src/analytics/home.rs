//! `GET home-summary/` (Django `CompanyDashboardSummaryAPIView`):
//! `{company, quick_stats, stat_cards, talent_pool}`.
//!
//! The figures are Django's: postings that are not deleted, their views,
//! every application to the company's jobs and its hires. Each card's delta
//! is the count within the period. What differs (W4-COM-15):
//! - `period` is `7d`, `30d` or `90d`; anything else is 30 days (Django
//!   counted the whole history and echoed the text);
//! - the views card's delta is `null` (views are not stored by day; Django
//!   repeated the total);
//! - `delta_type` follows the delta: `increase` above 0, else `neutral`.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Duration, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::{ApiResult, Message, ok_with};
use platform::pagination::query_last;
use platform::time::now_micros;
use serde_json::{Value, json};

use super::{actor, learners, pool};
use crate::CompaniesState;

/// The periods the summary knows; anything else is 30 days.
pub const PERIODS: [(&str, i64); 3] = [("7d", 7), ("30d", 30), ("90d", 90)];

/// The period of `raw` and its days.
///
/// ```
/// use companies::analytics::home::period;
/// assert_eq!(period(Some("period=7d")), ("7d", 7));
/// assert_eq!(period(Some("period=1y")), ("30d", 30));
/// assert_eq!(period(None), ("30d", 30));
/// ```
pub fn period(raw: Option<&str>) -> (&'static str, i64) {
    let asked = query_last(raw, "period");
    PERIODS.iter().copied().find(|(p, _)| asked.as_deref() == Some(*p)).unwrap_or(("30d", 30))
}

/// One stat card.
///
/// ```
/// use companies::analytics::home::card;
/// let c = card(("hired", "Hired"), 4, Some(0), "7d");
/// assert_eq!(c.to_string(), r#"{"key":"hired","label":"Hired","value":4,"delta":0,"delta_type":"neutral","period":"7d"}"#);
/// assert_eq!(card(("total_views", "Total views"), 9, None, "30d")["delta"], serde_json::Value::Null);
/// ```
pub fn card((key, label): (&str, &str), value: i64, delta: Option<i64>, period: &str) -> Value {
    let kind = if delta.is_some_and(|d| d > 0) { "increase" } else { "neutral" };
    json!({"key": key, "label": label, "value": value, "delta": delta, "delta_type": kind, "period": period})
}

#[derive(sqlx::FromRow)]
struct Figures {
    status: String,
    logo: Option<String>,
    jobs: i64,
    jobs_since: i64,
    views: i64,
    apps: i64,
    apps_since: i64,
    hired: i64,
    hired_since: i64,
}

/// The figures' query: `?` = the period's start ×3, then the company id.
const FIGURES: &str = "SELECT c.status, c.logo,
    (SELECT COUNT(*) FROM company_jobs j WHERE j.company_id = c.id AND j.is_deleted = 0) AS jobs,
    (SELECT COUNT(*) FROM company_jobs j WHERE j.company_id = c.id AND j.is_deleted = 0 AND j.created_at >= ?) AS jobs_since,
    (SELECT CAST(COALESCE(SUM(j.total_views), 0) AS SIGNED) FROM company_jobs j
      WHERE j.company_id = c.id AND j.is_deleted = 0) AS views,
    (SELECT COUNT(*) FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id WHERE j.company_id = c.id) AS apps,
    (SELECT COUNT(*) FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id
      WHERE j.company_id = c.id AND a.applied_at >= ?) AS apps_since,
    (SELECT COUNT(*) FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id
      WHERE j.company_id = c.id AND a.status = 'Selected') AS hired,
    (SELECT COUNT(*) FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id
      WHERE j.company_id = c.id AND a.status = 'Selected' AND a.applied_at >= ?) AS hired_since
  FROM company c WHERE c.id = ?";

/// `GET home-summary/`.
pub async fn summary(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let a = actor(&st.core.pool, user.id(), raw).await?;
    let w = learners(raw)?;
    let (name, days) = period(raw);
    let since: NaiveDateTime = now_micros() - Duration::days(days);
    let mut conn = st.core.pool.acquire().await?;
    let f: Figures =
        sqlx::query_as(FIGURES).bind(since).bind(since).bind(since).bind(&a.company.id).fetch_one(&mut *conn).await?;
    let talent = pool::payload(&mut conn, &w).await?;
    let c = &a.company;
    let cards = [
        card(("jobs_posted", "Jobs posted"), f.jobs, Some(f.jobs_since), name),
        card(("total_views", "Total views"), f.views, None, name),
        card(("applications", "Applications"), f.apps, Some(f.apps_since), name),
        card(("hired", "Hired"), f.hired, Some(f.hired_since), name),
    ];
    let data = json!({
        "company": {"id": c.id, "name": c.name, "slug": c.slug, "status": f.status, "logo": f.logo},
        "quick_stats": {"jobs_posted": f.jobs, "total_views": f.views, "applications": f.apps, "hired": f.hired},
        "stat_cards": cards,
        "talent_pool": talent,
    });
    Ok(ok_with(&Message::general("Company dashboard summary fetched successfully"), &data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_figures_bind_their_marks_in_order() {
        assert_eq!(FIGURES.matches('?').count(), 4);
        assert!(FIGURES.ends_with("c.id = ?"));
        assert!(FIGURES.find("j.created_at >= ?").unwrap() < FIGURES.find("a.applied_at >= ?").unwrap());
        assert_eq!(card(("a", "A"), 1, Some(2), "7d")["delta_type"], "increase");
    }
}
