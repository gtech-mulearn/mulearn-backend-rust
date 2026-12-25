//! The mentor's own sessions (Django `MentorSessionListAPI`,
//! session_views.py:50-91): `session/list/` and `session/list/{id}/`.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::paged;
use platform::pagination::{PageQuery, query_last};
use platform::sql::{Arg, Where};

use super::audience::LIST;
use super::{NOT_FOUND, Row, items, one};
use crate::{MentorsState, access};

/// The list's filter: the caller's live sessions, then `status` and the
/// search box.
///
/// ```
/// let w = mentors::sessions::own::filter("m1", Some("status=SCHEDULED&search=x"));
/// assert!(w.sql().starts_with("s.created_by = ? AND s.is_deleted = 0 AND s.status = ?"));
/// assert_eq!(w.args().len(), 4);
/// ```
pub fn filter(user_id: &str, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("s.created_by = ? AND s.is_deleted = 0", [Arg::Str(user_id.to_owned())]);
    if let Some(status) = query_last(raw, "status").filter(|v| !v.is_empty()) {
        w.and("s.status = ?", [Arg::Str(status)]);
    }
    w.search(&["s.title", "s.description"], PageQuery::parse(raw).search.as_deref());
    w
}

/// GET `session/list/`.
///
/// # Errors
/// 403 without the Mentor role, or a failed query.
pub async fn list(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let w = filter(user.id(), raw.as_deref());
    let page = LIST.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    Ok(paged::respond(&items(&page.rows), &page.pagination))
}

/// GET `session/list/{id}/`: one of the caller's live sessions.
///
/// # Errors
/// 403 without the Mentor role, Django's 404 text, or a failed query.
pub async fn detail(State(st): State<MentorsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let args = vec![Arg::Str(id), Arg::Str(user.id().to_owned())];
    let row = one(&mut conn, "s.id = ? AND s.created_by = ? AND s.is_deleted = 0", args)
        .await?
        .ok_or_else(|| ApiError::coded(404, NOT_FOUND))?;
    Ok(ok(&row.json(true)))
}
