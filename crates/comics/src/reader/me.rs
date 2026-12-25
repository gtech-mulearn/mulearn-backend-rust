//! The caller's own reading (Django `ReaderDashboardAPI`, `MyBookmarksAPI`,
//! `MyReadingProgressAPI`).
//!
//! - `me/` counts every link and progress row, deleted and unpublished
//!   comics included, as Django counts them.
//! - The two lists skip deleted comics; search looks at the comic's title
//!   and slug.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::SortMap;
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::json;

use crate::ComicsState;
use crate::comments::list::search_text;
use crate::users;

/// `GET reader/me/`: `{user{id, full_name, muid}, stats{total_likes,
/// total_bookmarks, in_progress}}`.
///
/// # Errors
/// 404 "User not found" when the account is gone.
pub async fn dashboard(State(st): State<ComicsState>, user: AuthUser) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let me = users::minimal(&mut conn, &[user.id()])
        .await?
        .remove(user.id())
        .ok_or_else(|| ApiError::NotFoundText("User not found".into()))?;
    let (likes, bookmarks, progress): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM comic_like_link WHERE user_id = ?), \
         (SELECT COUNT(*) FROM comic_bookmark_link WHERE user_id = ?), \
         (SELECT COUNT(*) FROM comic_reading_progress WHERE user_id = ?)",
    )
    .bind(user.id())
    .bind(user.id())
    .bind(user.id())
    .fetch_one(&mut *conn)
    .await?;
    let stats = json!({"total_likes": likes, "total_bookmarks": bookmarks, "in_progress": progress});
    Ok(envelope::ok(&json!({"user": me, "stats": stats})))
}

/// A bookmark row (Django `PaginatedBookmarkSerializer`).
#[derive(Debug, sqlx::FromRow)]
struct BookmarkRow {
    id: String,
    comic_id: String,
    title: String,
    slug: String,
    cover_image_key: Option<String>,
    created_at: NaiveDateTime,
}

/// A bookmark as listed.
#[derive(Debug, Serialize)]
struct Bookmark {
    id: String,
    comic_id: String,
    title: String,
    slug: String,
    cover_image_key: Option<String>,
    bookmarked_at: String,
}

/// A progress row (Django `PaginatedProgressSerializer`).
#[derive(Debug, sqlx::FromRow)]
struct ProgressRow {
    id: String,
    comic_id: String,
    title: String,
    slug: String,
    cover_image_key: Option<String>,
    last_chapter_id: Option<String>,
    last_page_number: Option<i32>,
    updated_at: NaiveDateTime,
}

/// A progress row as listed.
#[derive(Debug, Serialize)]
struct Progress {
    id: String,
    comic_id: String,
    title: String,
    slug: String,
    cover_image_key: Option<String>,
    last_chapter_id: Option<String>,
    last_page_number: Option<i32>,
    last_read_at: String,
}

/// The rows of `user_id` in the table aliased `alias`, on live comics,
/// matching the search.
fn mine(user_id: &str, alias: &str, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and(format!("{alias}.user_id = ?"), [Arg::Str(user_id.to_owned())])
        .and("c.deleted_at IS NULL", [])
        .search(&["c.title", "c.slug"], search_text(raw).as_deref());
    w
}

/// `GET reader/me/bookmarks/`: newest bookmark first.
///
/// # Errors
/// Database errors.
pub async fn bookmarks(State(st): State<ComicsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let list = List {
        count_from: "FROM comic_bookmark_link b JOIN comic c ON c.id = b.comic_id",
        select: "SELECT b.id, c.id AS comic_id, c.title, c.slug, c.cover_image_key, b.created_at \
                 FROM comic_bookmark_link b JOIN comic c ON c.id = b.comic_id",
        sort: SortMap(&[]),
        tiebreak: "b.id",
        default_order: "b.created_at DESC, b.id ASC",
    };
    let w = mine(user.id(), "b", raw.as_deref());
    let page = list.fetch::<BookmarkRow>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<Bookmark> = page
        .rows
        .into_iter()
        .map(|r| Bookmark {
            id: r.id,
            comic_id: r.comic_id,
            title: r.title,
            slug: r.slug,
            cover_image_key: r.cover_image_key,
            bookmarked_at: drf_datetime(r.created_at),
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `GET reader/me/progress/`: most recently read first.
///
/// # Errors
/// Database errors.
pub async fn progress(State(st): State<ComicsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let list = List {
        count_from: "FROM comic_reading_progress p JOIN comic c ON c.id = p.comic_id",
        select: "SELECT p.id, c.id AS comic_id, c.title, c.slug, c.cover_image_key, p.last_chapter_id, \
                 p.last_page_number, p.updated_at FROM comic_reading_progress p JOIN comic c ON c.id = p.comic_id",
        sort: SortMap(&[]),
        tiebreak: "p.id",
        default_order: "p.updated_at DESC, p.id ASC",
    };
    let w = mine(user.id(), "p", raw.as_deref());
    let page = list.fetch::<ProgressRow>(&st.core.pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let data: Vec<Progress> = page
        .rows
        .into_iter()
        .map(|r| Progress {
            id: r.id,
            comic_id: r.comic_id,
            title: r.title,
            slug: r.slug,
            cover_image_key: r.cover_image_key,
            last_chapter_id: r.last_chapter_id,
            last_page_number: r.last_page_number,
            last_read_at: drf_datetime(r.updated_at),
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mine_keeps_the_callers_rows_on_live_comics() {
        let w = mine("u1", "b", Some("search=x"));
        assert_eq!(w.sql(), "b.user_id = ? AND c.deleted_at IS NULL AND (c.title LIKE ? OR c.slug LIKE ?)");
        assert_eq!(w.args()[0], Arg::Str("u1".into()));
        assert_eq!(mine("u1", "p", None).sql(), "p.user_id = ? AND c.deleted_at IS NULL");
    }
}
