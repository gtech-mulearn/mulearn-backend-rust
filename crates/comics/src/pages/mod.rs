//! Chapter pages (`ChapterPageListCreateAPI`, `ChapterPageDetailAPI`,
//! `ChapterPageReorderAPI`, `ChapterRegisterImagesAPI`), for any login:
//!
//! | Route (`muComics/…`) | Methods | Access |
//! |---|---|---|
//! | `chapters/{id}/pages/` | GET; POST | who sees the chapter (H-Q8); creator and editors |
//! | `chapters/{id}/pages/reorder/` | POST | creator and editors |
//! | `chapters/{id}/pages/register/` | POST | creator and editors |
//! | `chapters/pages/{id}/` | PATCH, DELETE | creator and editors |
//!
//! - Pages of deleted chapters and comics are gone (W4-MUC-9); an archived
//!   chapter refuses every change.
//! - A page stays in its chapter (W4-MUC-1); its image is a file the caller
//!   uploaded (W4-MUC-3).
//! - Numbers: [`numbers`] (W4-MUC-6, W4-MUC-7).

pub mod numbers;
pub mod order;
pub mod write;

use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use axum::routing::{get, patch, post};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::SortMap;
use platform::sql::Arg;
use serde_json::Value;
use sqlx::MySqlConnection;

use crate::access::{self, Chapter, Comic, Viewer};
use crate::chapters::CHAPTER_NOT_FOUND;
use crate::chapters::render::{self, PAGE_COLUMNS, PageRow};
use crate::{ComicsState, PREFIX};

/// Django's answer for a missing page (404/404).
pub const PAGE_NOT_FOUND: &str = "Page not found.";

/// The list's SQL: Django's `sort_fields`; by number by default (W4-MUC-17).
const LIST: List<'static> = List {
    count_from: "FROM chapter_page p",
    select: "SELECT p.id, p.chapter_id, p.page_number, p.image_key, p.created_at FROM chapter_page p",
    sort: SortMap(&[("page_number", &["p.page_number"]), ("created_at", &["p.created_at"])]),
    tiebreak: "p.id",
    default_order: "p.page_number ASC, p.id ASC",
};

/// The live chapter `id` of a live comic, or 404 "Chapter not found.".
///
/// # Errors
/// 404, or a database error.
pub async fn chapter_or_404(conn: &mut MySqlConnection, id: &str) -> ApiResult<(Chapter, Comic)> {
    access::live_chapter(conn, id).await?.ok_or_else(|| ApiError::NotFoundText(CHAPTER_NOT_FOUND.into()))
}

/// The live page `id` of a live chapter of a live comic, with both, or
/// 404 "Page not found.".
///
/// # Errors
/// 404, or a database error.
pub async fn page_or_404(conn: &mut MySqlConnection, id: &str) -> ApiResult<(PageRow, Chapter, Comic)> {
    let not_found = || ApiError::NotFoundText(PAGE_NOT_FOUND.into());
    let sql = format!("SELECT {PAGE_COLUMNS} FROM chapter_page p WHERE p.id = ? AND p.deleted_at IS NULL");
    let page: PageRow =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(&mut *conn).await?.ok_or_else(not_found)?;
    let (chapter, comic) = access::live_chapter(conn, &page.chapter_id).await?.ok_or_else(not_found)?;
    Ok((page, chapter, comic))
}

/// `GET chapters/{id}/pages/`: the chapter's live pages, paged.
///
/// # Errors
/// 404 "Chapter not found." for a chapter that is missing or hidden from
/// the caller (H-Q8).
pub async fn list(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let (chapter, comic) = chapter_or_404(&mut conn, &id).await?;
    if !viewer.sees_chapter(&mut conn, &comic, &chapter).await? {
        return Err(ApiError::NotFoundText(CHAPTER_NOT_FOUND.into()));
    }
    drop(conn);
    let filter = "p.chapter_id = ? AND p.deleted_at IS NULL";
    let page = LIST.fetch::<PageRow>(&st.core.pool, raw.as_deref(), filter, &[Arg::Str(chapter.id)]).await?;
    let rows: Vec<Value> = page.rows.iter().map(|p| render::page(&st.core.media, p)).collect();
    Ok(paged::respond(&rows, &page.pagination))
}

/// This module's routes.
pub(crate) fn routes() -> Router<ComicsState> {
    Router::new()
        .route(&format!("{PREFIX}/chapters/{{id}}/pages/"), get(list).post(write::create))
        .route(&format!("{PREFIX}/chapters/{{id}}/pages/reorder/"), post(order::reorder))
        .route(&format!("{PREFIX}/chapters/{{id}}/pages/register/"), post(order::register))
        .route(&format!("{PREFIX}/chapters/pages/{{id}}/"), patch(write::patch).delete(write::remove))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_reads_page_columns() {
        assert_eq!(LIST.select, format!("SELECT {PAGE_COLUMNS} FROM chapter_page p"));
        assert_eq!(LIST.order(Some("sortBy=-page_number")), "p.page_number DESC, p.id ASC");
        assert_eq!(LIST.order(None), "p.page_number ASC, p.id ASC");
    }
}
