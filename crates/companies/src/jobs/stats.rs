//! `jobs/{job_id}/view/` and `jobs/{job_id}/analytics/` (Django
//! `TrackJobViewAPIView`, `CompanyJobEngagementAnalyticsAPIView`,
//! job_views.py:706-810).
//!
//! The view counter is anonymous. It counts a listed posting
//! ([`platform::jobs::LISTED`]: W4-COM-8, Django skipped the company status
//! and the expiry) once an hour per client, keyed on
//! [`platform::client_ip`] (W4-COM-27) under Django's cache key
//! `job_view_dedup:{job}:{ip}`.
//! When the cache cannot answer, the view is not counted (W4-COM-32: Django
//! answered 500).
//!
//! The analytics check the caller's company before the job, as Django did: a
//! caller who acts for no company gets [`profile::NOT_FOUND`] (no error
//! code); a missing job or another company's job gets [`not_found`].

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::Utc;
use platform::auth::AuthUser;
use platform::client_ip::ClientIp;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::jobs::{FROM, LISTED};
use serde_json::{Map, json};

use super::{visible, with_actor};
use crate::{CompaniesState, actor, impact, profile};

/// An unknown or unlisted job.
pub const NOT_FOUND: &str = "Job not found or access denied.";
/// How long a client's view is remembered, in seconds.
pub const DEDUPE_SECS: i64 = 3600;
/// Sets the key when absent, for [`DEDUPE_SECS`]: 1 when set, 0 when held.
pub const DEDUPE: &str = "if redis.call('SET', KEYS[1], ARGV[1], 'NX', 'EX', ARGV[2]) then return 1 end return 0";

/// The not-found answer, with Django's `error_code`.
pub fn not_found() -> ApiError {
    let mut extra = Map::new();
    extra.insert("error_code".into(), json!("JOB_NOT_FOUND"));
    ApiError::Coded { code: 404, message: Box::new(Message { general: vec![json!(NOT_FOUND)], extra }) }
}

/// The cache name of a client's view of a job.
///
/// ```
/// assert_eq!(companies::jobs::stats::dedupe_key("j1", "10.0.0.1"), "job_view_dedup:j1:10.0.0.1");
/// ```
pub fn dedupe_key(job_id: &str, ip: &str) -> String {
    format!("job_view_dedup:{job_id}:{ip}")
}

/// `POST jobs/{job_id}/view/`.
pub async fn view(
    State(st): State<CompaniesState>,
    ClientIp(ip): ClientIp,
    Path(job_id): Path<String>,
) -> ApiResult<Response> {
    let sql = format!("SELECT j.id {FROM} WHERE j.id = ? AND {LISTED}");
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(&job_id)
        .bind(Utc::now().naive_utc())
        .fetch_optional(&st.core.pool)
        .await?;
    let job = found.ok_or_else(not_found)?;
    let fresh: Option<i64> =
        st.core.django_cache.eval("job_view", DEDUPE, &dedupe_key(&job, &ip.to_string()), &[1, DEDUPE_SECS]).await;
    if fresh != Some(1) {
        return Ok(ok_with(&Message::general("Job view already tracked recently."), &json!({})));
    }
    sqlx::query("UPDATE company_jobs SET total_views = total_views + 1 WHERE id = ?")
        .bind(&job)
        .execute(&st.core.pool)
        .await?;
    Ok(ok_with(&Message::general("Job view tracked successfully."), &json!({})))
}

/// `conversion_rate_percentage`: applications per view in percent, two
/// decimals; `0.0` without views.
///
/// ```
/// use companies::jobs::stats::conversion;
/// assert_eq!((conversion(1, 3), conversion(5, 0)), (33.33, 0.0));
/// ```
pub fn conversion(applications: i64, views: i64) -> f64 {
    if views > 0 { impact::round2(applications as f64 / views as f64 * 100.0) } else { 0.0 }
}

/// `GET jobs/{job_id}/analytics/`.
pub async fn analytics(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(job_id): Path<String>,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    actor::require(&mut conn, user.id(), None, ApiError::coded(404, profile::NOT_FOUND)).await?;
    let (job, a) = with_actor(&mut conn, user.id(), &job_id, false, NOT_FOUND).await.map_err(|e| match e {
        ApiError::Coded { code: 404, .. } => not_found(),
        other => other,
    })?;
    if !visible(&a, &job, user.id()) {
        return Err(not_found());
    }
    let (views, applications, hired): (i64, i64, i64) = sqlx::query_as(
        "SELECT CAST(j.total_views AS SIGNED), COUNT(a.id), CAST(COALESCE(SUM(a.status = 'Selected'), 0) AS SIGNED)
           FROM company_jobs j LEFT JOIN user_job_application a ON a.job_id = j.id WHERE j.id = ? GROUP BY j.id",
    )
    .bind(&job.id)
    .fetch_one(&mut *conn)
    .await?;
    let data = json!({
        "job_id": job.id,
        "job_title": job.title,
        "total_views": views,
        "total_applications": applications,
        "total_hired": hired,
        "conversion_rate_percentage": conversion(applications, views),
    });
    Ok(ok_with(&Message::general("Job analytics fetched successfully"), &data))
}
