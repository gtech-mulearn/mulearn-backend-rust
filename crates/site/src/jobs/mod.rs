//! `GET public/jobs/` (`job_views.py::PublicJobAPI`): active job postings
//! of verified companies, paged, as `{data, pagination}`.
//!
//! - Listed: `status` Active, not deleted, the company verified, and not
//!   past `expires_at` ([`platform::jobs`], W1-B12: Django listed postings
//!   whose expiry had passed until the daily task closed them; the task's
//!   rule is used here).
//! - `search` matches title, location, job type or company name; `sortBy`
//!   takes `title` or `created_at`. Without one the newest come first, then
//!   by id (W1-B41: Django had no order).
//! - `eligibility` is shown to a logged-in viewer only ([`eligibility`]);
//!   otherwise `null`. A refused token is an anonymous viewer, as Django's
//!   `is_logged_in`.
//!
//! Rules, eligibility facts and names are loaded for the whole page at once
//! (W1-B13: Django ran about four queries per posting).
//!
//! `rejection_reason` is `null` here (W4-COM-4: it held the owner's internal
//! revision note). The company crate renders its own job lists with
//! [`render`], showing the reason to the company only.

pub mod eligibility;

use std::collections::HashMap;

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDateTime, Utc};
use platform::auth::MaybeUser;
use platform::envelope::ApiResult;
use platform::jobs::{FROM, LISTED};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where, fetch_in};
use platform::time::drf_datetime;
use serde_json::{Value, json};

use crate::{SiteState, json_text};

/// `sort_fields` of `PublicJobAPI`.
pub const SORT: SortMap = SortMap(&[("title", &["j.title"]), ("created_at", &["j.created_at"])]);

/// The columns `search` matches.
const SEARCHED: &[&str] = &["j.title", "j.location", "j.job_type", "c.name"];
/// The columns of a [`JobRow`] (`JobListSerializer`); follow with
/// [`platform::jobs::FROM`] and [`JOINS`].
pub const SELECT: &str = "SELECT j.id, c.name AS company_name, c.logo AS company_logo, j.title, j.experience,
    j.job_description, j.location, j.salary_range, CAST(j.job_type AS CHAR) AS job_type,
    CAST(j.status AS CHAR) AS status, j.duration_value, CAST(j.duration_unit AS CHAR) AS duration_unit,
    CAST(j.hourly_rate AS CHAR) AS hourly_rate, CAST(j.deliverables AS CHAR) AS deliverables, j.stipend,
    CAST(j.certificate_provided AS CHAR) AS certificate_provided, j.created_at, cu.full_name AS created_by_name,
    j.rejection_reason, j.approved_at, au.full_name AS approved_by_name, j.expires_at";

/// The creator and approver names of a [`JobRow`].
pub const JOINS: &str = "LEFT JOIN `user` cu ON cu.id = j.created_by LEFT JOIN `user` au ON au.id = j.approved_by";

/// A job posting as [`SELECT`] reads it.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct JobRow {
    pub id: String,
    pub company_name: String,
    pub company_logo: Option<String>,
    pub title: String,
    pub experience: Option<String>,
    pub job_description: Option<String>,
    pub location: Option<String>,
    pub salary_range: Option<String>,
    pub job_type: String,
    pub status: String,
    pub duration_value: Option<u16>,
    pub duration_unit: Option<String>,
    pub hourly_rate: Option<String>,
    pub deliverables: Option<String>,
    pub stipend: Option<String>,
    pub certificate_provided: Option<String>,
    pub created_at: NaiveDateTime,
    pub created_by_name: Option<String>,
    pub rejection_reason: Option<String>,
    pub approved_at: Option<NaiveDateTime>,
    pub approved_by_name: Option<String>,
    pub expires_at: Option<NaiveDateTime>,
}

/// Whether a job list shows `rejection_reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reasons {
    /// The company's own lists.
    Shown,
    /// Public and learner lists: always `null` (W4-COM-4).
    Hidden,
}

#[derive(sqlx::FromRow)]
struct RuleRow {
    id: String,
    job_id: String,
    rule_type: String,
    rule_value: String,
}

fn item(j: &JobRow, rules: &[RuleRow], eligibility: &Value, reasons: Reasons) -> Value {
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
        "rejection_reason": if reasons == Reasons::Shown { json!(j.rejection_reason) } else { Value::Null },
        "approved_at": j.approved_at.map(drf_datetime),
        "approved_by_name": j.approved_by_name,
        "expires_at": j.expires_at.map(drf_datetime),
    })
}

/// `GET public/jobs/`.
pub async fn list(State(st): State<SiteState>, user: MaybeUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let mut w = Where::default();
    w.and(LISTED, [Arg::Time(Utc::now().naive_utc())]);
    w.search(SEARCHED, PageQuery::parse(raw.as_deref()).search.as_deref());
    let select = format!("{SELECT} {FROM} {JOINS}");
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SORT,
        tiebreak: "j.id",
        default_order: "j.created_at DESC, j.id ASC",
    };
    let page = list.fetch::<JobRow>(pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data = render(pool, &page.rows, user.0.as_ref().map(platform::auth::AuthUser::id), Reasons::Hidden).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `JobListSerializer` of `jobs`, with their rules loaded at once and the
/// `eligibility` of `viewer` (`null` without one).
///
/// # Errors
/// A failed query.
pub async fn render(
    pool: &sqlx::MySqlPool,
    jobs: &[JobRow],
    viewer: Option<&str>,
    reasons: Reasons,
) -> sqlx::Result<Vec<Value>> {
    let job_ids: Vec<&str> = jobs.iter().map(|j| j.id.as_str()).collect();
    let rules: Vec<RuleRow> = fetch_in(
        pool,
        "SELECT id, job_id, rule_type, rule_value FROM company_job_rules WHERE job_id IN ({ids}) ORDER BY created_at, id",
        &[],
        &job_ids,
    )
    .await?;
    let mut by_job: HashMap<String, Vec<RuleRow>> = HashMap::new();
    for r in rules {
        by_job.entry(r.job_id.clone()).or_default().push(r);
    }
    let learner = match viewer {
        Some(id) => {
            let skills: Vec<&str> =
                by_job.values().flatten().filter(|r| r.rule_type == "skill").map(|r| r.rule_value.as_str()).collect();
            Some(eligibility::learner(pool, id, &skills).await?)
        }
        None => None,
    };
    Ok(jobs
        .iter()
        .map(|j| {
            let rules = by_job.get(j.id.as_str()).map_or(&[][..], Vec::as_slice);
            let pairs: Vec<(&str, &str)> =
                rules.iter().map(|r| (r.rule_type.as_str(), r.rule_value.as_str())).collect();
            let elig = learner.as_ref().map_or(Value::Null, |l| eligibility::check(&pairs, l));
            item(j, rules, &elig, reasons)
        })
        .collect())
}
