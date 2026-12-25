//! `GET chapters/?comic_id=` and `GET chapters/{id}/`
//! (`ChapterListCreateView.get`, `ChapterDetailView.get`), for any login.
//!
//! - A draft or archived comic, and a draft or archived chapter, are seen
//!   by the comic's creator, its editors and Admins only (H-Q8): anyone
//!   else gets the not-found answer, and the list shows them published
//!   chapters only.
//! - Chapters of a deleted comic are gone (W4-MUC-9).
//! - The list's default order is by number (W4-MUC-17: Django's had none).

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where};
use serde_json::Value;

use super::render::{self, CHAPTER_SELECT, ChapterRow};
use super::{CHAPTER_NOT_FOUND, COMIC_NOT_FOUND};
use crate::ComicsState;
use crate::access::{self, Viewer};
use crate::status::{INVALID_STATUS, Status};

/// Django's refusal without a comic.
pub const COMIC_ID_REQUIRED: &str = "comic_id query parameter is required.";

/// The list's SQL: Django's `sort_fields`; by number by default.
const LIST: List<'static> = List {
    count_from: "FROM chapter ch",
    select: CHAPTER_SELECT,
    sort: SortMap(&[("chapter_number", &["ch.chapter_number"]), ("created_at", &["ch.created_at"])]),
    tiebreak: "ch.id",
    default_order: "ch.chapter_number ASC, ch.id ASC",
};

/// The list's filter: live chapters of `comic_id`, published ones only
/// when `public_only`, the `status` asked for and the search text.
///
/// ```
/// use comics::chapters::read::filter;
/// let w = filter(Some("search=x"), "c1", true, None);
/// assert_eq!(w.sql(), "ch.comic_id = ? AND ch.deleted_at IS NULL AND ch.status = 'published' AND (ch.title LIKE ?)");
/// let w = filter(None, "c1", false, Some(comics::status::Status::Draft));
/// assert_eq!(w.sql(), "ch.comic_id = ? AND ch.deleted_at IS NULL AND ch.status = ?");
/// ```
pub fn filter(raw: Option<&str>, comic_id: &str, public_only: bool, status: Option<Status>) -> Where {
    let mut w = Where::default();
    w.and("ch.comic_id = ? AND ch.deleted_at IS NULL", [Arg::Str(comic_id.to_owned())]);
    if public_only {
        w.and("ch.status = 'published'", []);
    }
    if let Some(s) = status {
        w.and("ch.status = ?", [Arg::Str(s.as_str().to_owned())]);
    }
    w.search(&["ch.title"], PageQuery::parse(raw).search.as_deref());
    w
}

/// `GET chapters/?comic_id=`: the comic's chapters the caller sees, paged.
///
/// # Errors
/// 400 without `comic_id` or for an unknown `status`; 404 "Comic not
/// found." for a comic that is missing or hidden from the caller.
pub async fn list(State(st): State<ComicsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let raw = raw.as_deref();
    let comic_id =
        query_last(raw, "comic_id").filter(|c| !c.is_empty()).ok_or_else(|| ApiError::bad(COMIC_ID_REQUIRED))?;
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let comic = access::live_comic(&mut conn, &comic_id)
        .await?
        .ok_or_else(|| ApiError::NotFoundText(COMIC_NOT_FOUND.into()))?;
    if !viewer.sees(&mut conn, &comic).await? {
        return Err(ApiError::NotFoundText(COMIC_NOT_FOUND.into()));
    }
    let status = match query_last(raw, "status").filter(|s| !s.is_empty()) {
        Some(s) => Some(Status::parse(&s).ok_or_else(|| ApiError::bad(INVALID_STATUS))?),
        None => None,
    };
    let public_only = !viewer.sees_unpublished(&mut conn, &comic).await?;
    drop(conn);
    let w = filter(raw, &comic.id, public_only, status);
    let page = LIST.fetch::<ChapterRow>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let rows: Vec<Value> = page.rows.iter().map(|c| render::list_row(&st.core.media, c)).collect();
    Ok(paged::respond(&rows, &page.pagination))
}

/// `GET chapters/{id}/`: `Chapter "<title>" retrieved successfully.` and
/// the chapter in full.
///
/// # Errors
/// 404 "Chapter not found." for a chapter that is missing or hidden.
pub async fn one(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let not_found = || ApiError::NotFoundText(CHAPTER_NOT_FOUND.into());
    let (chapter, comic) = access::live_chapter(&mut conn, &id).await?.ok_or_else(not_found)?;
    if !viewer.sees_chapter(&mut conn, &comic, &chapter).await? {
        return Err(not_found());
    }
    let row = render::chapter_row(&mut conn, &chapter.id).await?;
    let data = render::detail(&mut conn, &st.core.media, &row).await?;
    let text = format!("Chapter \"{}\" retrieved successfully.", row.title);
    Ok(envelope::ok_with(&Message::general(text), &data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requested_sorts_keep_django_keys() {
        assert_eq!(LIST.order(Some("sortBy=-created_at")), "ch.created_at DESC, ch.id ASC");
        assert_eq!(LIST.order(Some("sortBy=title")), "ch.chapter_number ASC, ch.id ASC");
    }
}
