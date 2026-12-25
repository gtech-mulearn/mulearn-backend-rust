//! `jobs/` GET, `jobs/pending/` and `jobs/{job_id}/` GET (Django
//! `CompanyJobAPI.get`, `CompanyPendingJobListAPI`, `CompanyJobDetailAPI.get`,
//! job_views.py:107-165, :253-290).
//!
//! Lists are paged and ordered newest first, then by id, without a `sortBy`
//! (W4-COM-22: Django's company list had no order). `search` matches title,
//! location and job type (and the author's name on the pending list);
//! `sortBy` takes `title` or `created_at`. The company sees
//! `rejection_reason`.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::jobs::FROM;
use platform::paged::{self, List};
use platform::pagination::PageQuery;
use platform::sql::{Arg, Where};
use site::jobs::{JOINS, JobRow, Reasons, SELECT, render};

use super::{NOT_FOUND, PENDING, shown, visible, with_actor};
use crate::public::SORT;
use crate::{CompaniesState, actor, profile};

/// The pending list's refusal to mentors (body code 403).
pub const NOT_PENDING_VIEWER: &str = "You are not authorized to view pending jobs.";

async fn page(st: &CompaniesState, raw: Option<&str>, w: &Where) -> ApiResult<Response> {
    let select = format!("{SELECT} {FROM} {JOINS}");
    let count_from = format!("{FROM} {JOINS}");
    let list = List {
        count_from: &count_from,
        select: &select,
        sort: SORT,
        tiebreak: "j.id",
        default_order: "j.created_at DESC, j.id",
    };
    let page = list.fetch::<JobRow>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data = render(&st.core.pool, &page.rows, None, Reasons::Shown).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET jobs/`: every job for the owner and co-admins; active jobs and
/// their own for a mentor.
pub async fn list(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let wanted = actor::wanted(raw.as_deref());
    let a = actor::require(&mut conn, user.id(), wanted.as_deref(), ApiError::coded(404, profile::NOT_FOUND)).await?;
    drop(conn);
    let mut w = Where::default();
    w.and("j.company_id = ? AND j.is_deleted = 0", [Arg::Str(a.company.id.clone())]);
    if !a.manages() {
        w.and("(j.status = 'Active' OR j.created_by = ?)", [Arg::Str(user.id().to_owned())]);
    }
    w.search(&["j.title", "j.location", "j.job_type"], PageQuery::parse(raw.as_deref()).search.as_deref());
    page(&st, raw.as_deref(), &w).await
}

/// `GET jobs/pending/`: the owner's and co-admins' queue.
pub async fn pending(State(st): State<CompaniesState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let wanted = actor::wanted(raw.as_deref());
    let a = actor::require(&mut conn, user.id(), wanted.as_deref(), ApiError::coded(404, profile::NOT_FOUND)).await?;
    drop(conn);
    a.must_manage(NOT_PENDING_VIEWER)?;
    let mut w = Where::default();
    w.and(
        "j.company_id = ? AND j.is_deleted = 0 AND j.status = ?",
        [Arg::Str(a.company.id.clone()), Arg::Str(PENDING.to_owned())],
    );
    w.search(
        &["j.title", "j.location", "j.job_type", "cu.full_name"],
        PageQuery::parse(raw.as_deref()).search.as_deref(),
    );
    page(&st, raw.as_deref(), &w).await
}

/// `GET jobs/{job_id}/`.
pub async fn detail(
    State(st): State<CompaniesState>,
    user: AuthUser,
    Path(job_id): Path<String>,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let (job, a) = with_actor(&mut conn, user.id(), &job_id, false, NOT_FOUND).await?;
    drop(conn);
    if !visible(&a, &job, user.id()) {
        return Err(ApiError::coded(404, NOT_FOUND));
    }
    let item = shown(&st.core.pool, &job.id).await?.ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    Ok(ok(&item))
}
