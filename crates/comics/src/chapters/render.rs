//! Chapters and pages as Django's serializers send them
//! (`ChapterListSerializer`, `ChapterDetailSerializer`,
//! `ChapterPageSerializer`).
//!
//! - `chapter_number` is text with two places (`"1.00"`).
//! - A chapter's cover and a page's `image_key` are absolute URLs of this
//!   server's media (an `http(s)` value is kept); a blank value stays as
//!   stored, as `if data.get(...)` left it.

use chrono::NaiveDateTime;
use platform::media::MediaStore;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::users;

/// The columns of a [`ChapterRow`] from the table aliased `ch`.
pub const CHAPTER_COLUMNS: &str = "ch.id, ch.comic_id, ch.title, ch.slug, ch.description, \
    CAST(ch.chapter_number AS CHAR) AS chapter_number, ch.cover_image_key, ch.status, ch.published_at, \
    ch.created_by, ch.created_at, ch.updated_by, ch.updated_at";

/// `SELECT` [`CHAPTER_COLUMNS`] `FROM chapter ch`.
pub const CHAPTER_SELECT: &str = "SELECT ch.id, ch.comic_id, ch.title, ch.slug, ch.description, \
    CAST(ch.chapter_number AS CHAR) AS chapter_number, ch.cover_image_key, ch.status, ch.published_at, \
    ch.created_by, ch.created_at, ch.updated_by, ch.updated_at FROM chapter ch";

/// The columns of a [`PageRow`] from the table aliased `p`.
pub const PAGE_COLUMNS: &str = "p.id, p.chapter_id, p.page_number, p.image_key, p.created_at";

/// A chapter as stored.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ChapterRow {
    /// Its id.
    pub id: String,
    /// Its comic's id.
    pub comic_id: String,
    /// Its title.
    pub title: String,
    /// Its slug.
    pub slug: String,
    /// Its description.
    pub description: Option<String>,
    /// Its number as stored (`"1.00"`).
    pub chapter_number: String,
    /// Its cover reference as stored.
    pub cover_image_key: Option<String>,
    /// Its state.
    pub status: String,
    /// When it was published.
    pub published_at: Option<NaiveDateTime>,
    /// Who made it.
    pub created_by: String,
    /// When.
    pub created_at: NaiveDateTime,
    /// Who changed it last.
    pub updated_by: String,
    /// When.
    pub updated_at: NaiveDateTime,
}

/// A page as stored.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct PageRow {
    /// Its id.
    pub id: String,
    /// Its chapter's id.
    pub chapter_id: String,
    /// Its number in the chapter.
    pub page_number: u32,
    /// Its image reference as stored.
    pub image_key: String,
    /// When it was added.
    pub created_at: NaiveDateTime,
}

/// A stored image reference as the serializers send it: blank as stored,
/// anything else through [`MediaStore::stored_url`].
///
/// ```
/// use comics::chapters::render::image;
/// use platform::media::MediaStore;
/// use serde_json::json;
/// let m = MediaStore::new("/srv", "http://media.test");
/// assert_eq!(image(&m, Some("comics/chapters/a.png")), json!("http://media.test/muback-media/comics/chapters/a.png"));
/// assert_eq!(image(&m, Some("https://cdn.example/a.png")), json!("https://cdn.example/a.png"));
/// assert_eq!(image(&m, Some("")), json!(""));
/// assert_eq!(image(&m, Some("  ")), json!(null));
/// assert_eq!(image(&m, None), json!(null));
/// ```
pub fn image(media: &MediaStore, value: Option<&str>) -> Value {
    match value {
        Some(v) if !v.is_empty() => json!(media.stored_url(Some(v))),
        other => json!(other),
    }
}

/// A list row (`ChapterListSerializer`).
pub fn list_row(media: &MediaStore, c: &ChapterRow) -> Value {
    json!({
        "id": c.id,
        "comic": c.comic_id,
        "title": c.title,
        "slug": c.slug,
        "chapter_number": c.chapter_number,
        "cover_image_key": image(media, c.cover_image_key.as_deref()),
        "status": c.status,
        "published_at": c.published_at.map(drf_datetime),
        "created_at": drf_datetime(c.created_at),
    })
}

/// A page (`ChapterPageSerializer`).
pub fn page(media: &MediaStore, p: &PageRow) -> Value {
    json!({
        "id": p.id,
        "chapter": p.chapter_id,
        "page_number": p.page_number,
        "image_key": image(media, Some(&p.image_key)),
        "created_at": drf_datetime(p.created_at),
    })
}

/// The chapter `id` as stored, deleted or not.
///
/// # Errors
/// Database errors.
pub async fn chapter_row(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<ChapterRow> {
    let sql = format!("{CHAPTER_SELECT} WHERE ch.id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(&mut *conn).await
}

/// The live pages of `chapter_id`, by number.
///
/// # Errors
/// Database errors.
pub async fn live_pages(conn: &mut MySqlConnection, chapter_id: &str) -> sqlx::Result<Vec<PageRow>> {
    let sql = format!(
        "SELECT {PAGE_COLUMNS} FROM chapter_page p WHERE p.chapter_id = ? AND p.deleted_at IS NULL \
         ORDER BY p.page_number"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(chapter_id).fetch_all(&mut *conn).await
}

/// A chapter in full (`ChapterDetailSerializer`): its live pages and both
/// users, in two more queries.
///
/// # Errors
/// Database errors.
pub async fn detail(conn: &mut MySqlConnection, media: &MediaStore, c: &ChapterRow) -> sqlx::Result<Value> {
    let pages = live_pages(conn, &c.id).await?;
    let people = users::minimal(conn, &[c.created_by.as_str(), c.updated_by.as_str()]).await?;
    Ok(json!({
        "id": c.id,
        "comic": c.comic_id,
        "title": c.title,
        "slug": c.slug,
        "description": c.description,
        "chapter_number": c.chapter_number,
        "cover_image_key": image(media, c.cover_image_key.as_deref()),
        "status": c.status,
        "published_at": c.published_at.map(drf_datetime),
        "pages": pages.iter().map(|p| page(media, p)).collect::<Vec<_>>(),
        "created_by": people.get(&c.created_by),
        "created_at": drf_datetime(c.created_at),
        "updated_by": people.get(&c.updated_by),
        "updated_at": drf_datetime(c.updated_at),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(10, 0, s).unwrap()
    }

    fn row() -> ChapterRow {
        ChapterRow {
            id: "h1".into(),
            comic_id: "c1".into(),
            title: "One".into(),
            slug: "one".into(),
            description: None,
            chapter_number: "1.00".into(),
            cover_image_key: Some("comics/chapters/x.png".into()),
            status: "draft".into(),
            published_at: None,
            created_by: "u1".into(),
            created_at: at(1),
            updated_by: "u1".into(),
            updated_at: at(2),
        }
    }

    #[test]
    fn the_select_reads_every_column() {
        assert_eq!(CHAPTER_SELECT, format!("SELECT {CHAPTER_COLUMNS} FROM chapter ch"));
    }

    #[test]
    fn list_rows_carry_djangos_keys() {
        let m = MediaStore::new("/srv", "http://media.test");
        let v = list_row(&m, &row());
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "id",
                "comic",
                "title",
                "slug",
                "chapter_number",
                "cover_image_key",
                "status",
                "published_at",
                "created_at"
            ]
        );
        assert_eq!(v["cover_image_key"], "http://media.test/muback-media/comics/chapters/x.png");
        assert_eq!(v["published_at"], Value::Null);
        assert_eq!(v["created_at"], "2026-12-25T10:00:01Z");
    }

    #[test]
    fn pages_carry_djangos_keys() {
        let m = MediaStore::new("/srv", "http://media.test");
        let p = PageRow {
            id: "p1".into(),
            chapter_id: "h1".into(),
            page_number: 3,
            image_key: "https://cdn.example/p.png".into(),
            created_at: at(5),
        };
        assert_eq!(
            page(&m, &p),
            json!({"id": "p1", "chapter": "h1", "page_number": 3, "image_key": "https://cdn.example/p.png",
                   "created_at": "2026-12-25T10:00:05Z"})
        );
    }
}
