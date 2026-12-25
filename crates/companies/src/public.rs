//! The public company page: `profile/public/{slug}/` and its jobs
//! (Django `PublicCompanyProfileAPI`, company_views.py:766-779, and
//! `PublicCompanyJobListAPI`, job_views.py:576-604).
//!
//! Both are anonymous. Each answer is kept 60 s per slug (per slug and query
//! for the jobs), and each client is limited to 60 requests a minute on its
//! address (owner ruling Q9, W4-COM-29). A slug
//! that is not a verified company answers "Company not found." (body code
//! 404), also cached.
//!
//! The jobs are the company's listed postings ([`platform::jobs::LISTED`]:
//! active, not expired), newest first then by id, with `rejection_reason`
//! `null` (W4-COM-4) and no eligibility, as Django's.

use std::time::Duration;

use axum::extract::{Path, RawQuery, State};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::Utc;
use moka::future::Cache;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::jobs::{FROM, LISTED};
use platform::memo;
use platform::paged::List;
use platform::pagination::{PageQuery, Pagination, SortMap};
use platform::sql::{Arg, Where};
use platform::throttle::{Limiter, Rate};
use serde::Serialize;
use site::jobs::{JOINS, JobRow, Reasons, SELECT, render};

use crate::rows::{self, Row};
use crate::{CompaniesState, impact};

/// Neither a verified company nor any (body code 404).
pub const NOT_FOUND: &str = "Company not found.";

/// How long an answer is kept.
pub const FRESH: Duration = Duration::from_mins(1);

/// Answers kept by slug (and query): `None` is the not-found answer.
pub type Answers<K> = Cache<K, Option<Bytes>>;

/// A cache of [`FRESH`] answers.
pub fn answers<K: std::hash::Hash + Eq + Send + Sync + 'static>() -> Answers<K> {
    Cache::builder().max_capacity(2048).time_to_live(FRESH).build()
}

/// The per-client limit of both routes (60 a minute, times the throttle
/// factor).
pub fn limiter(scope: &'static str, factor: u32) -> Limiter {
    Limiter::new(scope, Rate::per_minute(60).times(factor))
}

/// `sort_fields` of the jobs list.
pub const SORT: SortMap = SortMap(&[("title", &["j.title"]), ("created_at", &["j.created_at"])]);

/// The columns the jobs `search` matches.
const SEARCHED: &[&str] = &["j.title", "j.location", "j.job_type"];

fn answer(found: Option<Bytes>) -> Response {
    match found {
        Some(bytes) => envelope::json_bytes(axum::http::StatusCode::OK, bytes),
        None => ApiError::coded(404, NOT_FOUND).into_response(),
    }
}

/// `GET profile/public/{slug}/`.
pub async fn profile(
    State(st): State<CompaniesState>,
    ClientIp(ip): ClientIp,
    Path(slug): Path<String>,
) -> ApiResult<Response> {
    st.profile_limit.check(&ip.to_string())?;
    let pool = st.core.pool.clone();
    let built = memo::get_or_build(&st.profiles, slug.clone(), "company profile", async move {
        let mut conn = pool.acquire().await?;
        let Some(row) = verified(&mut conn, &slug).await? else { return Ok::<_, anyhow::Error>(None) };
        let collaboration = impact::collaborations(&mut conn, &row.id).await?;
        let summary = if row.publish_impact_report {
            impact::summary(&mut conn, &row.id, &row.name, row.org_id.as_deref()).await?
        } else {
            serde_json::Value::Null
        };
        Ok(Some(envelope::success_bytes(&row.public(collaboration, summary))?))
    })
    .await?;
    Ok(answer(built))
}

/// The verified company of `slug`.
async fn verified(conn: &mut sqlx::MySqlConnection, slug: &str) -> sqlx::Result<Option<Row>> {
    let sql = format!("{} WHERE c.slug = ? AND c.status = 'verified' ORDER BY c.id LIMIT 1", rows::SELECT);
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(slug).fetch_optional(conn).await
}

#[derive(Serialize)]
struct Paged<'a> {
    data: &'a [serde_json::Value],
    pagination: &'a Pagination,
}

/// `GET profile/public/{slug}/jobs/`.
pub async fn jobs(
    State(st): State<CompaniesState>,
    ClientIp(ip): ClientIp,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    st.jobs_limit.check(&ip.to_string())?;
    let pool = st.core.pool.clone();
    let key = (slug.clone(), raw.clone().unwrap_or_default());
    let built = memo::get_or_build(&st.public_jobs, key, "company public jobs", async move {
        let company: Option<String> =
            sqlx::query_scalar("SELECT id FROM company WHERE slug = ? AND status = 'verified' ORDER BY id LIMIT 1")
                .bind(&slug)
                .fetch_optional(&pool)
                .await?;
        let Some(company) = company else { return Ok::<_, anyhow::Error>(None) };
        let mut w = Where::default();
        w.and(LISTED, [Arg::Time(Utc::now().naive_utc())]);
        w.and("j.company_id = ?", [Arg::Str(company)]);
        w.search(SEARCHED, PageQuery::parse(raw.as_deref()).search.as_deref());
        let select = format!("{SELECT} {FROM} {JOINS}");
        let list = List {
            count_from: FROM,
            select: &select,
            sort: SORT,
            tiebreak: "j.id",
            default_order: "j.created_at DESC, j.id",
        };
        let page = list.fetch::<JobRow>(&pool, raw.as_deref(), &w.sql(), w.args()).await?;
        let data = render(&pool, &page.rows, None, Reasons::Hidden).await?;
        Ok(Some(envelope::success_bytes(&Paged { data: &data, pagination: &page.pagination })?))
    })
    .await?;
    Ok(answer(built))
}
