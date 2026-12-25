//! `GET comments/comic/{id}/list/` and `comments/chapter/{id}/list/`
//! (Django `ComicCommentListAPI`, `ChapterCommentListAPI`): top-level
//! comments, newest first, each with its live replies.
//!
//! - Lenient: a refused token reads as anonymous (`MaybeUser`).
//! - The comic, or the chapter and its comic, must be live and seen by
//!   the caller ([`crate::access`], H-Q8, W4-MUC-2, W4-MUC-9); otherwise
//!   Django's 404 "Comic not found" / "Chapter not found".
//! - A deleted top-level comment stays while it has a live reply.

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use platform::auth::MaybeUser;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{SortMap, query_last};
use platform::sql::{Arg, Where};

use super::{COLUMNS, Row, render};
use crate::ComicsState;
use crate::access::{Viewer, live_chapter, live_comic};
use crate::status::Status;

/// Django's text when the comic is missing or hidden.
pub const COMIC_NOT_FOUND: &str = "Comic not found";

/// Django's text when the chapter is missing or hidden.
pub const CHAPTER_NOT_FOUND: &str = "Chapter not found";

/// A top-level comment, kept while it is live or has a live reply.
const SHOWN_TOP: &str = "cc.parent_id IS NULL AND (cc.deleted_at IS NULL OR EXISTS (SELECT 1 FROM comic_comment \
                         lr WHERE lr.parent_id = cc.id AND lr.deleted_at IS NULL))";

/// The comments of a comic's chapters a caller may see: none of a deleted
/// chapter (W4-MUC-9), and of published chapters only unless the caller
/// sees the comic's unpublished items (W4-MUC-18).
///
/// ```
/// let all = comics::comments::list::chapter_term(true);
/// assert!(all.contains("deleted_at IS NULL") && !all.contains("published"));
/// assert!(comics::comments::list::chapter_term(false).contains("vc.status = 'published'"));
/// ```
pub fn chapter_term(sees_unpublished: bool) -> String {
    let status = if sees_unpublished { "" } else { " AND vc.status = 'published'" };
    format!(
        "(cc.chapter_id IS NULL OR EXISTS (SELECT 1 FROM chapter vc WHERE vc.id = cc.chapter_id AND vc.deleted_at \
         IS NULL{status}))"
    )
}

/// The list's search text (Django `if search_query:`): absent when empty.
///
/// ```
/// use comics::comments::list::search_text;
/// assert_eq!(search_text(Some("search=hi")).as_deref(), Some("hi"));
/// assert_eq!(search_text(Some("search=")), None);
/// assert_eq!(search_text(None), None);
/// ```
pub fn search_text(raw: Option<&str>) -> Option<String> {
    query_last(raw, "search").filter(|s| !s.is_empty())
}

/// The page of top-level comments `w` selects, rendered.
async fn respond(st: &ComicsState, viewer: &Viewer, raw: Option<&str>, mut w: Where) -> ApiResult<Response> {
    w.and(SHOWN_TOP, []).search(&["cc.message"], search_text(raw).as_deref());
    let select = format!("SELECT {COLUMNS} FROM comic_comment cc");
    let list = List {
        count_from: "FROM comic_comment cc",
        select: &select,
        sort: SortMap(&[]),
        tiebreak: "cc.id",
        default_order: "cc.created_at DESC, cc.id ASC",
    };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let data = render(&mut conn, &st.core.media, viewer.id(), page.rows).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET comments/comic/{id}/list/`: the comic's comments, its chapters'
/// included (as Django lists them).
///
/// # Errors
/// 404 "Comic not found" for a missing, deleted or hidden comic.
pub async fn comic(
    State(st): State<ComicsState>,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, user.as_ref()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let comic = live_comic(&mut conn, &id).await?.ok_or_else(|| ApiError::NotFoundText(COMIC_NOT_FOUND.into()))?;
    let unpublished = viewer.sees_unpublished(&mut conn, &comic).await?;
    if comic.status() != Status::Published && !unpublished {
        return Err(ApiError::NotFoundText(COMIC_NOT_FOUND.into()));
    }
    drop(conn);
    let mut w = Where::default();
    w.and("cc.comic_id = ?", [Arg::Str(comic.id)]).and(chapter_term(unpublished), []);
    respond(&st, &viewer, raw.as_deref(), w).await
}

/// `GET comments/chapter/{id}/list/`: the chapter's comments.
///
/// # Errors
/// 404 "Chapter not found" for a missing, deleted or hidden chapter, or
/// one of a deleted comic.
pub async fn chapter(
    State(st): State<ComicsState>,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, user.as_ref()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let not_found = || ApiError::NotFoundText(CHAPTER_NOT_FOUND.into());
    let (chapter, comic) = live_chapter(&mut conn, &id).await?.ok_or_else(not_found)?;
    if !viewer.sees_chapter(&mut conn, &comic, &chapter).await? {
        return Err(not_found());
    }
    drop(conn);
    let mut w = Where::default();
    w.and("cc.chapter_id = ?", [Arg::Str(chapter.id)]);
    respond(&st, &viewer, raw.as_deref(), w).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_level_term_keeps_deleted_parents_with_live_replies() {
        assert!(SHOWN_TOP.starts_with("cc.parent_id IS NULL"));
        assert!(SHOWN_TOP.contains("lr.parent_id = cc.id AND lr.deleted_at IS NULL"));
    }

    #[test]
    fn chapter_terms_always_hide_deleted_chapters() {
        for sees in [true, false] {
            assert!(chapter_term(sees).starts_with("(cc.chapter_id IS NULL OR EXISTS"));
        }
    }

    #[test]
    fn texts_match_django() {
        assert_eq!(COMIC_NOT_FOUND, "Comic not found");
        assert_eq!(CHAPTER_NOT_FOUND, "Chapter not found");
    }
}
