//! `GET comics/` and `GET comics/{comic_id}/` (`ComicListCreateView.get`,
//! `ComicDetailView.get`): a login is optional, a refused token is 403/1000.
//!
//! - Anonymous callers see published comics; a logged-in caller also sees
//!   the drafts and archived comics they created or edit, and Admins see
//!   every comic (H-Q8, W4-MUC-2).
//! - `?status=` (logged in only, as Django), `?genre=` (comma-separated
//!   slugs of active genres), `?search=` (title) and `?sortBy=`
//!   (`created_at`, `title`) narrow and order the list; without `sortBy`
//!   the order is by id, Django's `pk` default.
//! - A page costs five queries whatever its size.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::MaybeUserStrict;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::paged::{self, List};
use platform::pagination::{SortMap, query_last};
use platform::sql::{Arg, Where};

use super::render::{self, Row, SELECT};
use crate::ComicsState;
use crate::access::Viewer;
use crate::status::{INVALID_STATUS, Status};

/// The list's `sort_fields`.
pub const SORT: SortMap = SortMap(&[("created_at", &["c.created_at"]), ("title", &["c.title"])]);

/// The `?genre=` slugs: comma-separated, stripped, empty ones dropped.
///
/// ```
/// assert_eq!(comics::comic::read::genre_slugs(Some("genre=a,%20b%20,,")), ["a", "b"]);
/// assert!(comics::comic::read::genre_slugs(Some("genre=")).is_empty());
/// ```
pub fn genre_slugs(raw: Option<&str>) -> Vec<String> {
    query_last(raw, "genre")
        .map(|g| g.split(',').map(|s| platform::py::strip(s).to_owned()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

/// The list's condition for `viewer` and the query `raw`.
///
/// # Errors
/// 400 for a `status` that is not a state.
pub fn filter(viewer: &Viewer, raw: Option<&str>) -> ApiResult<Where> {
    let mut w = Where::default();
    w.and("c.deleted_at IS NULL", []);
    viewer.see_comics(&mut w, "c");
    if viewer.id().is_some()
        && let Some(status) = query_last(raw, "status").filter(|s| !s.is_empty())
    {
        let status = Status::parse(&status).ok_or_else(|| ApiError::bad(INVALID_STATUS))?;
        w.and("c.status = ?", [Arg::Str(status.as_str().to_owned())]);
    }
    let slugs = genre_slugs(raw);
    if !slugs.is_empty() {
        let term = format!(
            "EXISTS (SELECT 1 FROM comic_genre_link fl JOIN genre fg ON fg.id = fl.genre_id WHERE fl.comic_id = c.id \
             AND fg.is_active = 1 AND fg.slug IN ({}))",
            platform::sql::marks(slugs.len())
        );
        w.and(term, slugs.into_iter().map(Arg::Str));
    }
    let search = query_last(raw, "search").filter(|s| !s.is_empty());
    w.search(&["c.title"], search.as_deref());
    Ok(w)
}

/// `GET comics/`: a page of comics.
///
/// # Errors
/// 400 for a bad `status`; 403/1000 for a refused token.
pub async fn list(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, user.as_ref()).await?;
    let w = filter(&viewer, raw.as_deref())?;
    let list =
        List { count_from: "FROM comic c", select: SELECT, sort: SORT, tiebreak: "c.id", default_order: "c.id ASC" };
    let page = list.fetch::<Row>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let related = render::related(&mut conn, &page.rows).await?;
    let data: Vec<_> = page.rows.into_iter().map(|r| related.list_item(r)).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET comics/{comic_id}/`: one comic, for those who may see it.
///
/// # Errors
/// 400 "Comic not found." for a missing, deleted or hidden comic.
pub async fn one(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, user.as_ref()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let Some(row) = render::find(&mut conn, &id).await? else { return Err(super::not_found()) };
    if !viewer.sees(&mut conn, &row.comic()).await? {
        return Err(super::not_found());
    }
    let related = render::related(&mut conn, std::slice::from_ref(&row)).await?;
    let message = Message::general(format!("Comic \"{}\" retrieved successfully.", row.title));
    Ok(envelope::ok_with(&message, &related.detail(row)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anonymous_callers_ignore_status_and_see_published() {
        let w = filter(&Viewer::default(), Some("status=draft")).unwrap();
        assert_eq!(w.sql(), "c.deleted_at IS NULL AND c.status = 'published'");
    }

    #[test]
    fn members_filter_by_a_known_status_only() {
        let admin = Viewer::new(Some("a"), true);
        let w = filter(&admin, Some("status=archived")).unwrap();
        assert_eq!(w.sql(), "c.deleted_at IS NULL AND c.status = ?");
        assert_eq!(w.args(), &[Arg::Str("archived".into())]);
        assert!(filter(&admin, Some("status=Archived")).is_err());
        assert_eq!(filter(&admin, Some("status=")).unwrap().terms().len(), 1);
    }

    #[test]
    fn genres_and_search_add_terms() {
        let w = filter(&Viewer::new(Some("a"), true), Some("genre=x,y&search=moon")).unwrap();
        assert!(w.sql().contains("fg.slug IN (?, ?)") && w.sql().contains("fg.is_active = 1"));
        assert!(w.sql().ends_with("(c.title LIKE ?)"));
        assert_eq!(w.args().len(), 3);
    }

    #[test]
    fn the_sort_keys_are_djangos() {
        assert_eq!(SORT.order_by(Some("-title"), Some("c.id")).as_deref(), Some("c.title DESC, c.id ASC"));
        assert_eq!(SORT.order_by(Some("slug"), Some("c.id")), None);
    }
}
