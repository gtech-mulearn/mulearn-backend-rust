//! `GET dashboard/projects/` (`ProjectsAPIView.get`) and
//! `GET dashboard/projects/{id}/` (`ProjectDetailAPIView.get`).
//!
//! The list keeps Django's filters: `muid` (made by or with that person),
//! `created_by`, `status`, the search over title and description and the
//! `created_at` and `upvotes` sorts. Without `status` it shows published
//! projects, or every project of the caller's own page. With `status` it
//! shows that status among the projects the caller may see (W4-PRJ-11).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use serde_json::json;

use super::render::{self, Row, SELECT};
use super::{NOT_FOUND, VISIBLE, uuid_path, visible};
use crate::ProjectsState;

/// Upvotes of `p`, for the `upvotes` sort.
const UPVOTES: &str = "(SELECT COUNT(*) FROM projects_votes uv WHERE uv.project_id = p.id AND uv.vote = 'upvote')";

/// The list's SQL: Django's `sort_fields`; newest first by default.
const LIST: List<'static> = List {
    count_from: "FROM projects p LEFT JOIN `user` cu ON cu.id = p.created_by",
    select: SELECT,
    sort: SortMap(&[("created_at", &["p.created_at"]), ("upvotes", &[UPVOTES, "-p.created_at"])]),
    tiebreak: "p.id",
    default_order: "p.created_at DESC, p.id ASC",
};

/// The list's filter for `viewer` and the query string.
///
/// `owner` is whose page the list is (`muid`'s active account, or
/// `created_by` as sent); a page that is the viewer's own shows every
/// status, as in Django.
pub fn filter(raw: Option<&str>, viewer: &str, owner: Option<&str>) -> Where {
    let param = |k: &str| query_last(raw, k).filter(|v| !v.is_empty());
    let mut w = Where::default();
    if let Some(muid) = param("muid") {
        w.and(
            "(cu.muid = ? OR EXISTS (SELECT 1 FROM project_members fm JOIN `user` fu ON fu.id = fm.user_id
               WHERE fm.project_id = p.id AND fu.muid = ?))",
            [Arg::Str(muid.clone()), Arg::Str(muid)],
        );
    } else if let Some(by) = param("created_by") {
        w.and("p.created_by = ?", [Arg::Str(by)]);
    }
    if let Some(status) = param("status") {
        w.and("p.status = ?", [Arg::Str(status)]);
        w.and(VISIBLE, [Arg::Str(viewer.to_owned()), Arg::Str(viewer.to_owned())]);
    } else if owner != Some(viewer) {
        w.and("p.status = 'published'", []);
    }
    w.search(&["p.title", "p.description"], PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET dashboard/projects/`: `{data: {Projects: [P]}, pagination}`.
pub async fn list(State(st): State<ProjectsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let owner = match query_last(raw, "muid").filter(|m| !m.is_empty()) {
        Some(muid) => {
            let sql = format!("SELECT u.id FROM `user` u WHERE u.muid = ? AND {}", platform::db::ACTIVE);
            sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql)).bind(muid).fetch_optional(&st.core.pool).await?
        }
        None => query_last(raw, "created_by").filter(|c| !c.is_empty()),
    };
    let w = filter(raw, user.id(), owner.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let projects = render::projects(&st, &mut conn, page.rows).await?;
    Ok(paged::respond(&json!({"Projects": projects}), &page.pagination))
}

/// `GET dashboard/projects/{id}/`: `{Project: P}`; 400 "project not
/// found" for an unknown or hidden one (W4-PRJ-2: Django answered 500).
pub async fn one(State(st): State<ProjectsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let id = uuid_path(&id)?;
    let mut conn = st.core.pool.acquire().await?;
    if visible(&mut conn, id, user.id()).await?.is_none() {
        return Err(ApiError::bad(NOT_FOUND));
    }
    let project = render::one(&st, &mut conn, id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    Ok(envelope::ok(&json!({"Project": project})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(raw: &str, owner: Option<&str>) -> Vec<String> {
        filter(Some(raw), "me", owner).terms().to_vec()
    }

    #[test]
    fn without_status_only_published_unless_it_is_my_page() {
        assert_eq!(terms("", None), ["p.status = 'published'"]);
        assert_eq!(terms("created_by=me", Some("me")), ["p.created_by = ?"]);
        assert_eq!(terms("created_by=you", Some("you")), ["p.created_by = ?", "p.status = 'published'"]);
        assert_eq!(terms("created_by=ME", Some("ME")).len(), 2, "ids compare exactly, as Django's !=");
        assert!(terms("muid=x", Some("me"))[0].starts_with("(cu.muid = ?"));
        assert_eq!(terms("muid=&created_by=", None), ["p.status = 'published'"], "empty values are ignored");
    }

    #[test]
    fn a_status_narrows_what_the_viewer_may_see() {
        let t = terms("status=draft&search=x", Some("me"));
        assert_eq!(t[0], "p.status = ?");
        assert_eq!(t[1], VISIBLE);
        assert_eq!(t[2], "(p.title LIKE ? OR p.description LIKE ?)");
        let w = filter(Some("status=draft"), "me", None);
        assert_eq!(w.args(), [Arg::Str("draft".into()), Arg::Str("me".into()), Arg::Str("me".into())]);
    }

    #[test]
    fn upvotes_sort_counts_upvotes_then_newest() {
        assert_eq!(LIST.order(Some("sortBy=-upvotes")), format!("{UPVOTES} DESC, p.created_at DESC, p.id ASC"));
        assert_eq!(LIST.order(Some("sortBy=created_at")), "p.created_at ASC, p.id ASC");
        assert_eq!(LIST.order(None), "p.created_at DESC, p.id ASC");
    }
}
