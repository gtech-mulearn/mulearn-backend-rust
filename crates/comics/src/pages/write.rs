//! `POST chapters/{id}/pages/`, `PATCH` and `DELETE chapters/pages/{id}/`
//! (`ChapterPageListCreateAPI.post`, `ChapterPageDetailAPI`), for the
//! comic's creator and editors, on chapters that are not archived.
//!
//! - The body is Django's `ChapterPageSerializer`: `page_number` and
//!   `image_key` (`id`, `chapter` and `created_at` are known keys, any
//!   other is "Unknown field."). A create files the page under the path's
//!   chapter, as Django did; an edit that names `chapter` is refused
//!   (W4-MUC-1).
//! - `image_key` is a file the caller uploaded, or the stored one again
//!   (W4-MUC-3).
//! - A number a deleted page holds can be used again (W4-MUC-7).

use axum::extract::{Path, Request, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::multipart::read_files;
use platform::form::{Body, CharSpec, Errors, REQUIRED};
use platform::time::now_micros;
use serde_json::json;

use super::numbers::{self, is_number_clash, number_taken};
use super::{chapter_or_404, page_or_404};
use crate::ComicsState;
use crate::access::{CHAPTER_ARCHIVED, Viewer};
use crate::chapters::form::Owner;
use crate::chapters::render::{self, PageRow};

/// The keys the serializer knows.
pub const FIELDS: [&str; 5] = ["id", "chapter", "page_number", "image_key", "created_at"];

/// The refusal of a page edit that names a chapter.
pub const CHAPTER_FIXED: &str = "This field cannot be changed.";

/// An image reference: the model's 255 characters, no blank.
const IMAGE: CharSpec = CharSpec::text(255);

/// The fields a page body sets.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Fields {
    /// The number.
    pub page_number: Option<u32>,
    /// The image reference to store.
    pub image_key: Option<String>,
}

/// Reads a page body: strict keys, then each field in order. `current`
/// is the stored page on an edit.
///
/// # Errors
/// The serializer's errors, in the general message.
pub async fn fields(body: &Body, owner: Owner<'_>, current: Option<&PageRow>) -> ApiResult<Fields> {
    if let Some(e) = body.shape_errors() {
        return Err(e.into_general_error());
    }
    if let Some(e) = body.unknown_fields(&FIELDS) {
        return Err(e.into_general_error());
    }
    let create = current.is_none();
    let mut e = Errors::default();
    if !create && body.get("chapter").is_some() {
        e.add("chapter", CHAPTER_FIXED);
    }
    let mut f = Fields::default();
    match body.get("page_number") {
        Some(v) => match numbers::read(v) {
            Ok(n) => f.page_number = Some(n),
            Err(m) => e.add("page_number", m),
        },
        None if create => e.add("page_number", REQUIRED),
        None => {}
    }
    match body.char("image_key", &IMAGE, create) {
        Ok(Some(text)) => match owner.reference(&text, current.map(|p| p.image_key.as_str())).await {
            Ok(key) => f.image_key = Some(key),
            Err(m) => e.add("image_key", m),
        },
        Ok(None) => {}
        Err(m) => e.add("image_key", m),
    }
    if e.is_empty() { Ok(f) } else { Err(e.into_general_error()) }
}

/// A write's error as the answer: a number clash is the serializer's error.
fn clash(e: sqlx::Error) -> ApiError {
    if is_number_clash(&e) { number_taken().into_general_error() } else { e.into() }
}

/// `POST chapters/{id}/pages/`: "Page added successfully." and the page.
///
/// # Errors
/// 404 "Chapter not found."; 400 for an archived chapter or refused
/// fields; 403 for a caller who does not edit the comic.
pub async fn create(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let (chapter, comic) = chapter_or_404(&mut conn, &id).await?;
    if chapter.is_archived() {
        return Err(ApiError::bad(CHAPTER_ARCHIVED));
    }
    if !viewer.edits(&mut conn, &comic).await? {
        return Err(ApiError::Forbidden("You do not have permission to add a page to this chapter.".into()));
    }
    drop(conn);
    let (body, _) = read_files(req, &[]).await?;
    let owner = Owner { uploads: &st.uploads, media: &st.core.media, user_id: user.id() };
    let f = fields(&body, owner, None).await?;
    let (number, image_key) = (f.page_number.unwrap_or(1), f.image_key.unwrap_or_default());
    let (page_id, now) = (uuid::Uuid::new_v4().to_string(), now_micros());
    let mut tx = st.core.pool.begin().await?;
    if numbers::live_number(&mut tx, &chapter.id, number, &page_id).await? {
        return Err(number_taken().into_general_error());
    }
    numbers::free_number(&mut tx, &chapter.id, number).await?;
    sqlx::query(
        "INSERT INTO chapter_page (id, chapter_id, page_number, image_key, updated_by, updated_at, created_by, \
         created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&page_id)
    .bind(&chapter.id)
    .bind(number)
    .bind(&image_key)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(clash)?;
    tx.commit().await?;
    let page = PageRow { id: page_id, chapter_id: chapter.id, page_number: number, image_key, created_at: now };
    Ok(envelope::ok_with(&Message::general("Page added successfully."), &render::page(&st.core.media, &page)))
}

/// `PATCH chapters/pages/{id}/`: "Page updated successfully." and the page.
///
/// # Errors
/// 404 "Page not found."; 400 for an archived chapter or refused fields;
/// 403 for a caller who does not edit the comic.
pub async fn patch(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let (page, chapter, comic) = page_or_404(&mut conn, &id).await?;
    if chapter.is_archived() {
        return Err(ApiError::bad(CHAPTER_ARCHIVED));
    }
    if !viewer.edits(&mut conn, &comic).await? {
        return Err(ApiError::Forbidden("You do not have permission to update this page.".into()));
    }
    drop(conn);
    let (body, _) = read_files(req, &[]).await?;
    let owner = Owner { uploads: &st.uploads, media: &st.core.media, user_id: user.id() };
    let f = fields(&body, owner, Some(&page)).await?;
    let now = now_micros();
    let mut tx = st.core.pool.begin().await?;
    if let Some(n) = f.page_number {
        if numbers::live_number(&mut tx, &chapter.id, n, &page.id).await? {
            return Err(number_taken().into_general_error());
        }
        numbers::free_number(&mut tx, &chapter.id, n).await?;
    }
    let number = f.page_number.unwrap_or(page.page_number);
    let image_key = f.image_key.unwrap_or_else(|| page.image_key.clone());
    sqlx::query("UPDATE chapter_page SET page_number = ?, image_key = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(number)
        .bind(&image_key)
        .bind(user.id())
        .bind(now)
        .bind(&page.id)
        .execute(&mut *tx)
        .await
        .map_err(clash)?;
    tx.commit().await?;
    let page = PageRow { page_number: number, image_key, ..page };
    Ok(envelope::ok_with(&Message::general("Page updated successfully."), &render::page(&st.core.media, &page)))
}

/// `DELETE chapters/pages/{id}/`: "Page deleted successfully." and `{id}`.
///
/// # Errors
/// 404 "Page not found."; 400 for an archived chapter; 403 for a caller
/// who does not edit the comic.
pub async fn remove(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let (page, chapter, comic) = page_or_404(&mut conn, &id).await?;
    if chapter.is_archived() {
        return Err(ApiError::bad(CHAPTER_ARCHIVED));
    }
    if !viewer.edits(&mut conn, &comic).await? {
        return Err(ApiError::Forbidden("You do not have permission to delete this page.".into()));
    }
    let now = now_micros();
    sqlx::query("UPDATE chapter_page SET deleted_at = ?, deleted_by = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(user.id())
        .bind(user.id())
        .bind(now)
        .bind(&page.id)
        .execute(&mut *conn)
        .await?;
    Ok(envelope::ok_with(&Message::general("Page deleted successfully."), &json!({"id": page.id})))
}

#[cfg(test)]
mod tests {
    use platform::media::MediaStore;
    use serde_json::{Value, json};

    use super::*;
    use crate::files::Uploads;

    async fn read(v: Value, current: Option<&PageRow>) -> ApiResult<Fields> {
        let m = MediaStore::new("/nonexistent", "http://media.test");
        let u = Uploads::new("/nonexistent", m.clone(), b"k");
        let Value::Object(map) = v else { panic!("an object") };
        fields(&Body::from_json(map), Owner { uploads: &u, media: &m, user_id: "u" }, current).await
    }

    fn stored() -> PageRow {
        let at = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
        PageRow { id: "p".into(), chapter_id: "h".into(), page_number: 2, image_key: "old.png".into(), created_at: at }
    }

    fn general(e: &ApiError) -> String {
        format!("{e:?}")
    }

    #[tokio::test]
    async fn a_create_needs_both_fields_and_ignores_chapter() {
        let e = general(&read(json!({"chapter": "other"}), None).await.unwrap_err());
        assert!(e.contains("page_number") && e.contains("image_key") && !e.contains(CHAPTER_FIXED), "{e}");
    }

    #[tokio::test]
    async fn an_edit_may_not_name_a_chapter() {
        let e = general(&read(json!({"chapter": "h"}), Some(&stored())).await.unwrap_err());
        assert!(e.contains(CHAPTER_FIXED), "{e}");
    }

    #[tokio::test]
    async fn an_edit_keeps_the_stored_image() {
        let f = read(json!({"image_key": "http://media.test/muback-media/old.png", "page_number": 4}), Some(&stored()))
            .await
            .unwrap();
        assert_eq!(f, Fields { page_number: Some(4), image_key: Some("old.png".into()) });
        assert_eq!(read(json!({}), Some(&stored())).await.unwrap(), Fields::default());
    }

    #[tokio::test]
    async fn unknown_keys_come_alone() {
        let e = general(&read(json!({"page_number": 0, "x": 1}), None).await.unwrap_err());
        assert!(e.contains("Unknown field.") && !e.contains("positive"), "{e}");
        assert!(read(json!({"id": "x", "created_at": "y", "page_number": 1, "image_key": "z"}), None).await.is_err());
    }
}
