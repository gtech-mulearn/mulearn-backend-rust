//! The Admins' company routes: `summary/`, `list/`, `{company_id}/` and
//! `verify/{company_id}/` (Django `CompanyAdminSummaryAPI`,
//! `CompanyListAPI`, `CompanyDetailAPI`, `CompanyVerifyAPI`,
//! company_views.py:430-570, :783-815). The reads need `company.view`,
//! verification `company.verify`.
//!
//! - `summary/` counts companies by status, jobs (not deleted, W4-COM-15)
//!   and company tasks, in one query.
//! - `list/` filters by `status`, `industry_sector`, `company_size`,
//!   `district_id`, `state_id` and `country_id`; searches name, slug, email
//!   and sector; sorts by name, status, sector, request or creation time;
//!   by default newest request first, then id.
//! - `{company_id}/` adds `verification_document_url`, `legal_name`,
//!   `registration_number` and `tax_id` to the detail (W4-COM-5).
//! - `verify/{company_id}/` verifies or rejects through
//!   [`lifecycle::decide`].

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use notify::dispatch::Outbox;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::form::{Body, CharSpec, Errors, REQUIRED};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use serde_json::{Value, json};

use crate::CompaniesState;
use crate::lifecycle::{self, Decision};
use crate::rows::{self, Row};

/// `{company_id}/` and `verify/{company_id}/` of an unknown id (body code 404).
pub const NOT_FOUND: &str = "Company not found.";
/// A rejection without a reason.
pub const REASON_REQUIRED: &str = "Rejection reason is required when rejecting.";

/// `sort_fields` of `list/`.
pub const SORT: SortMap = SortMap(&[
    ("name", &["c.name"]),
    ("status", &["c.status"]),
    ("industry_sector", &["c.industry_sector"]),
    ("verification_requested_at", &["c.verification_requested_at"]),
    ("created_at", &["c.created_at"]),
]);

/// The exact-match filters of `list/`: parameter and column.
pub const FILTERS: [(&str, &str); 6] = [
    ("status", "c.status"),
    ("industry_sector", "c.industry_sector"),
    ("company_size", "c.company_size"),
    ("district_id", "c.district_id"),
    ("state_id", "st.id"),
    ("country_id", "st.country_id"),
];

/// `GET summary/`.
pub async fn summary(State(st): State<CompaniesState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CompanyView).await?;
    let (total, verified, pending, rejected, deactivated, jobs, tasks): (i64, i64, i64, i64, i64, i64, i64) =
        sqlx::query_as(
            "SELECT COUNT(*), CAST(COALESCE(SUM(status = 'verified'), 0) AS SIGNED),
                    CAST(COALESCE(SUM(status = 'pending'), 0) AS SIGNED),
                    CAST(COALESCE(SUM(status = 'rejected'), 0) AS SIGNED),
                    CAST(COALESCE(SUM(status = 'deactivated'), 0) AS SIGNED),
                    (SELECT COUNT(*) FROM company_jobs WHERE is_deleted = 0),
                    (SELECT COUNT(*) FROM task_list WHERE submitted_by_company_id IS NOT NULL AND is_deleted = 0)
               FROM company",
        )
        .fetch_one(&st.core.pool)
        .await?;
    Ok(ok(&json!({
        "total_companies": total,
        "verified_companies": verified,
        "pending_companies": pending,
        "rejected_companies": rejected,
        "deactivated_companies": deactivated,
        "total_jobs": jobs,
        "total_company_tasks": tasks,
    })))
}

/// The `list/` filter of a query string.
pub fn filter(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    for (param, column) in FILTERS {
        if let Some(v) = query_last(raw, param).filter(|v| !v.is_empty()) {
            w.and(format!("{column} = ?"), [Arg::Str(v)]);
        }
    }
    w.search(&["c.name", "c.slug", "c.email", "c.industry_sector"], PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET list/`.
pub async fn list(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CompanyView).await?;
    let w = filter(raw.as_deref());
    let list = List {
        count_from: rows::FROM,
        select: rows::SELECT,
        sort: SORT,
        tiebreak: "c.id",
        default_order: "c.verification_requested_at DESC, c.id",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Row::list_item).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET {company_id}/`.
pub async fn detail(State(st): State<CompaniesState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CompanyView).await?;
    let mut conn = st.core.pool.acquire().await?;
    let row = rows::by_id(&mut conn, &id).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    Ok(ok(&row.admin_detail()))
}

/// `CompanyVerifySerializer`: the decision, or DRF's errors.
///
/// # Errors
/// The field errors.
pub fn decision(body: &Body) -> Result<Decision, Errors> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&["status", "rejection_reason"])) {
        return Err(e);
    }
    let mut e = Errors::default();
    let status = match body.get("status") {
        None => {
            e.add("status", REQUIRED);
            None
        }
        Some(v) => match platform::py::to_str(v).as_str() {
            "verified" if v.is_string() => Some(true),
            "rejected" if v.is_string() => Some(false),
            shown => {
                e.add("status", format!("\"{shown}\" is not a valid choice."));
                None
            }
        },
    };
    let spec = CharSpec { max_length: None, allow_null: false, allow_blank: true, trim: true };
    let reason = match body.char("rejection_reason", &spec, false) {
        Ok(r) => r.unwrap_or_default(),
        Err(m) => {
            e.add("rejection_reason", m);
            String::new()
        }
    };
    if !e.is_empty() {
        return Err(e);
    }
    match status {
        Some(true) => Ok(Decision::Verify),
        _ if reason.is_empty() => {
            e.add("non_field_errors", REASON_REQUIRED);
            Err(e)
        }
        _ => Ok(Decision::Reject(reason)),
    }
}

/// `PATCH verify/{company_id}/`.
pub async fn verify(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::CompanyVerify).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let c = lifecycle::lock(&mut tx, &id).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    if c.is("verified") {
        return Err(ApiError::bad(lifecycle::ALREADY_VERIFIED));
    }
    let d = decision(&body).map_err(Errors::into_message_error)?;
    let mut out = Outbox::new(&st.core);
    lifecycle::decide(&mut tx, &mut out, &c, user.id(), &d).await?;
    out.commit(tx).await?;
    st.core.permissions.invalidate(&c.company_user_id).await;
    let to = if d == Decision::Verify { "verified" } else { "rejected" };
    Ok(ok_message(format!("Company status updated to {to} successfully.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_body as body;

    #[test]
    fn decisions_follow_the_serializer() {
        assert_eq!(decision(&body(json!({"status": "verified"}))), Ok(Decision::Verify));
        assert_eq!(
            decision(&body(json!({"status": "rejected", "rejection_reason": " Docs "}))),
            Ok(Decision::Reject("Docs".into()))
        );
        let e = decision(&body(json!({"status": "rejected", "rejection_reason": ""}))).unwrap_err();
        assert_eq!(e.0["non_field_errors"], json!([REASON_REQUIRED]));
        let e = decision(&body(json!({"status": "Verified", "x": 1}))).unwrap_err();
        assert_eq!(e.0["x"], json!(["Unknown field."]));
        let e = decision(&body(json!({}))).unwrap_err();
        assert_eq!(e.0["status"], json!([REQUIRED]));
        let e = decision(&body(json!({"status": "Verified"}))).unwrap_err();
        assert_eq!(e.0["status"], json!(["\"Verified\" is not a valid choice."]));
    }

    #[test]
    fn list_filters_skip_blank_parameters() {
        let w = filter(Some("status=verified&state_id=&country_id=c1"));
        assert_eq!(w.args().len(), 2);
        assert!(w.sql().contains("st.country_id = ?") && !w.sql().contains("st.id = ?"));
    }
}
