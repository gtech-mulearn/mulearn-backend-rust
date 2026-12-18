//! `GET public/jobs/` (`job_views.py::PublicJobAPI`): active job postings
//! of verified companies, paged, as `{data, pagination}`.
//!
//! - Listed: `status` Active, not deleted, the company verified, and not
//!   past `expires_at` (W1-B12: Django listed postings whose expiry had
//!   passed until the daily task closed them; the task's rule is used here).
//! - `search` matches title, location, job type or company name; `sortBy`
//!   takes `title` or `created_at`. Without one the newest come first, then
//!   by id (W1-B41: Django had no order).
//! - `eligibility` is shown to a logged-in viewer only ([`eligibility`]);
//!   otherwise `null`. A refused token is an anonymous viewer, as Django's
//!   `is_logged_in`.
//!
//! Rules, eligibility facts and names are loaded for the whole page at once
//! (W1-B13: Django ran about four queries per posting).

pub mod eligibility;

use std::collections::HashMap;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDateTime, Utc};
use platform::auth::MaybeUser;
use platform::envelope::{self, ApiResult};
use platform::pagination::{PageQuery, SortMap, page_window, sort_by};
use platform::search::like_contains;
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::{SiteState, json_text};

/// `sort_fields` of `PublicJobAPI`.
pub const SORT: SortMap = SortMap(&[("title", &["j.title"]), ("created_at", &["j.created_at"])]);

const FROM: &str = "FROM company_jobs j JOIN company c ON c.id = j.company_id";
const LISTED: &str = "j.status = 'Active' AND j.is_deleted = 0 AND c.status = 'verified'
    AND (j.expires_at IS NULL OR j.expires_at >= ?)";
const SEARCH: &str = "(j.title LIKE ? OR j.location LIKE ? OR j.job_type LIKE ? OR c.name LIKE ?)";
const SELECT: &str = "SELECT j.id, c.name AS company_name, c.logo AS company_logo, j.title, j.experience,
    j.job_description, j.location, j.salary_range, CAST(j.job_type AS CHAR) AS job_type,
    CAST(j.status AS CHAR) AS status, j.duration_value, CAST(j.duration_unit AS CHAR) AS duration_unit,
    CAST(j.hourly_rate AS CHAR) AS hourly_rate, CAST(j.deliverables AS CHAR) AS deliverables, j.stipend,
    CAST(j.certificate_provided AS CHAR) AS certificate_provided, j.created_at, cu.full_name AS created_by_name,
    j.rejection_reason, j.approved_at, au.full_name AS approved_by_name, j.expires_at";

#[derive(sqlx::FromRow)]
struct JobRow {
    id: String,
    company_name: String,
    company_logo: Option<String>,
    title: String,
    experience: Option<String>,
    job_description: Option<String>,
    location: Option<String>,
    salary_range: Option<String>,
    job_type: String,
    status: String,
    duration_value: Option<u16>,
    duration_unit: Option<String>,
    hourly_rate: Option<String>,
    deliverables: Option<String>,
    stipend: Option<String>,
    certificate_provided: Option<String>,
    created_at: NaiveDateTime,
    created_by_name: Option<String>,
    rejection_reason: Option<String>,
    approved_at: Option<NaiveDateTime>,
    approved_by_name: Option<String>,
    expires_at: Option<NaiveDateTime>,
}

#[derive(sqlx::FromRow)]
struct RuleRow {
    id: String,
    job_id: String,
    rule_type: String,
    rule_value: String,
}

fn item(j: &JobRow, rules: &[RuleRow], eligibility: &Value) -> Value {
    json!({
        "id": j.id,
        "company_name": j.company_name,
        "company_logo": j.company_logo,
        "title": j.title,
        "experience": j.experience,
        "job_description": j.job_description,
        "location": j.location,
        "salary_range": j.salary_range,
        "job_type": j.job_type,
        "status": j.status,
        "duration_value": j.duration_value,
        "duration_unit": j.duration_unit,
        "hourly_rate": j.hourly_rate,
        "deliverables": json_text(j.deliverables.as_deref()),
        "stipend": j.stipend,
        "certificate_provided": j.certificate_provided,
        "rules": rules.iter().map(|r| json!({"id": r.id, "rule_type": r.rule_type, "rule_value": r.rule_value}))
            .collect::<Vec<_>>(),
        "eligibility": eligibility,
        "created_at": drf_datetime(j.created_at),
        "created_by_name": j.created_by_name,
        "rejection_reason": j.rejection_reason,
        "approved_at": j.approved_at.map(drf_datetime),
        "approved_by_name": j.approved_by_name,
        "expires_at": j.expires_at.map(drf_datetime),
    })
}

/// `GET public/jobs/`.
pub async fn list(State(st): State<SiteState>, user: MaybeUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let q = PageQuery::parse(raw.as_deref());
    let like = q.search.as_deref().map(like_contains);
    let filter = if like.is_some() { format!("{LISTED} AND {SEARCH}") } else { LISTED.to_owned() };
    let now = Utc::now().naive_utc();

    let mut count =
        sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) {FROM} WHERE {filter}"))).bind(now);
    if let Some(like) = &like {
        for _ in 0..4 {
            count = count.bind(like.clone());
        }
    }
    let count = count.fetch_one(pool).await?;
    let (range, pagination) = page_window(usize::try_from(count).unwrap_or(0), &q);
    let jobs: Vec<JobRow> = if range.is_empty() {
        Vec::new()
    } else {
        let order = SORT
            .order_by(sort_by(raw.as_deref()).as_deref(), Some("j.id"))
            .unwrap_or_else(|| "j.created_at DESC, j.id ASC".to_owned());
        let sql = format!(
            "{SELECT} {FROM} LEFT JOIN `user` cu ON cu.id = j.created_by LEFT JOIN `user` au ON au.id = j.approved_by
             WHERE {filter} ORDER BY {order} LIMIT ? OFFSET ?"
        );
        let mut rows = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(now);
        if let Some(like) = &like {
            for _ in 0..4 {
                rows = rows.bind(like.clone());
            }
        }
        rows.bind(range.len() as u64).bind(range.start as u64).fetch_all(pool).await?
    };

    let rules: Vec<RuleRow> = if jobs.is_empty() {
        Vec::new()
    } else {
        let sql = format!(
            "SELECT id, job_id, rule_type, rule_value FROM company_job_rules WHERE job_id IN ({}) ORDER BY created_at, id",
            vec!["?"; jobs.len()].join(", ")
        );
        let mut q = sqlx::query_as(sqlx::AssertSqlSafe(sql));
        for j in &jobs {
            q = q.bind(&j.id);
        }
        q.fetch_all(pool).await?
    };
    let mut by_job: HashMap<String, Vec<RuleRow>> = HashMap::new();
    for r in rules {
        by_job.entry(r.job_id.clone()).or_default().push(r);
    }
    let learner = match &user.0 {
        Some(u) => {
            let skills: Vec<&str> =
                by_job.values().flatten().filter(|r| r.rule_type == "skill").map(|r| r.rule_value.as_str()).collect();
            Some(eligibility::learner(pool, u.id(), &skills).await?)
        }
        None => None,
    };
    let data: Vec<Value> = jobs
        .iter()
        .map(|j| {
            let rules = by_job.get(j.id.as_str()).map_or(&[][..], Vec::as_slice);
            let pairs: Vec<(&str, &str)> =
                rules.iter().map(|r| (r.rule_type.as_str(), r.rule_value.as_str())).collect();
            let elig = learner.as_ref().map_or(Value::Null, |l| eligibility::check(&pairs, l));
            item(j, rules, &elig)
        })
        .collect();
    Ok(envelope::ok(&json!({ "data": data, "pagination": pagination })))
}
