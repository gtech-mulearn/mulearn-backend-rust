//! `GET feedback/list/`, `GET impact-report/` and
//! `PATCH impact-report/publish/` (Django `CompanyFeedbackListAPI`,
//! `CompanyImpactReportAPI`, `CompanyImpactReportPublishAPI`).
//!
//! The list and the report are for any company actor (an inactive mentor
//! gets nothing, owner ruling Q1); publishing is the owner's or a
//! co-admin's, and `publish` is a strict boolean (W4-COM-11). The list is
//! newest first, then by id (W4-COM-22); `interaction_type` filters it,
//! `search` matches the comment and `sortBy` takes `created_at` and
//! `rating`. The report is [`crate::impact::summary`], shared with the
//! public profile.

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok, ok_message};
use platform::form::{Body, Errors};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use platform::time::{drf_datetime, now_micros};
use serde_json::{Value, json};

use crate::CompaniesState;
use crate::form::checks::flag;
use crate::impact;
use crate::staff::{MANAGERS, NOT_FOUND, acting, managing};

const LIST: List<'static> = List {
    count_from: "FROM company_feedback f",
    select: "SELECT f.id, f.interaction_type, f.entity_id, u.full_name AS submitted_by_name, CAST(f.rating AS SIGNED) AS rating,
        f.comment, f.created_at FROM company_feedback f LEFT JOIN `user` u ON u.id = f.submitted_by",
    sort: SortMap(&[("created_at", &["f.created_at"]), ("rating", &["f.rating"])]),
    tiebreak: "f.id",
    default_order: "f.created_at DESC, f.id ASC",
};

#[derive(sqlx::FromRow)]
struct Feedback {
    id: String,
    interaction_type: String,
    entity_id: String,
    submitted_by_name: Option<String>,
    rating: i64,
    comment: Option<String>,
    created_at: NaiveDateTime,
}

/// The list's `WHERE` for company `id` and `raw`.
pub fn filter(id: &str, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("f.company_id = ?", [Arg::Str(id.to_owned())]);
    if let Some(kind) = query_last(raw, "interaction_type").filter(|k| !k.is_empty()) {
        w.and("f.interaction_type = ?", [Arg::Str(kind)]);
    }
    w.search(&["f.comment"], PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET feedback/list/`.
pub async fn list(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let a = acting(&st.core.pool, user.id(), raw, ApiError::coded(404, NOT_FOUND)).await?;
    let w = filter(&a.company.id, raw);
    let page = LIST.fetch::<Feedback>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page
        .rows
        .iter()
        .map(|f| {
            json!({
                "id": f.id, "interaction_type": f.interaction_type, "entity_id": f.entity_id,
                "submitted_by_name": f.submitted_by_name, "rating": f.rating, "comment": f.comment,
                "created_at": drf_datetime(f.created_at),
            })
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET impact-report/`.
pub async fn impact_report(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let a = acting(&st.core.pool, user.id(), raw.as_deref(), ApiError::coded(404, NOT_FOUND)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let c = &a.company;
    Ok(ok(&impact::summary(&mut conn, &c.id, &c.name, c.org_id.as_deref()).await?))
}

/// `PATCH impact-report/publish/`.
pub async fn publish(
    State(st): State<CompaniesState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse_object(&headers, &bytes)?;
    let a = managing(&st.core.pool, user.id(), raw.as_deref(), MANAGERS).await?;
    let on = flag(&body, "publish").map_err(Errors::into_message_error)?;
    sqlx::query("UPDATE company SET publish_impact_report = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(on)
        .bind(user.id())
        .bind(now_micros())
        .bind(&a.company.id)
        .execute(&st.core.pool)
        .await?;
    let word = if on { "published" } else { "unpublished" };
    Ok(ok_message(format!("Impact report {word} on your public profile.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_filters_by_company_type_and_comment() {
        let w = filter("c", Some("interaction_type=JOB&search=good"));
        assert_eq!(w.sql(), "f.company_id = ? AND f.interaction_type = ? AND (f.comment LIKE ?)");
        assert_eq!(w.args().len(), 3);
        assert_eq!(filter("c", Some("interaction_type=")).args().len(), 1);
    }
}
