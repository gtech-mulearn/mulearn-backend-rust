//! `POST chapters/`, `PATCH chapters/{id}/`, `DELETE chapters/{id}/`
//! (`ChapterListCreateView.post`, `ChapterDetailView.patch`, `.delete`).
//!
//! - Create and edit are for the comic's creator and editors; an archived
//!   chapter refuses edits.
//! - Delete is for the creator and Admins (H-Q5); it soft-deletes the
//!   chapter and its pages in one transaction.
//! - A number a deleted chapter holds can be used again (W4-MUC-7).
//! - The answer is the chapter as stored, with the write's times.

use axum::extract::{Path, Request, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::multipart::read_files;
use platform::form::{Errors, no_such_pk};
use platform::time::now_micros;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::form::{self, Owner};
use super::number;
use super::render::{self, ChapterRow};
use super::store::{self, WriteError, number_taken};
use super::{CHAPTER_NOT_FOUND, COMIC_NOT_FOUND};
use crate::ComicsState;
use crate::access::{self, CHAPTER_ARCHIVED, Viewer};

/// Django's refusal without a comic.
pub const COMIC_REQUIRED: &str = "comic is required.";

/// Django's refusal of a chapter moved to another comic.
pub const COMIC_FIXED: &str = "Chapter parent comic cannot be modified.";

/// A [`WriteError`] as the answer: the taken number as the serializer's
/// error, anything else as a database error.
fn refused(e: WriteError) -> ApiError {
    match e {
        WriteError::Taken => number_taken().into_general_error(),
        WriteError::Db(e) => e.into(),
    }
}

/// The chapter `row` in full with the message `Chapter "<title>" <done>.`.
async fn answer(st: &ComicsState, conn: &mut MySqlConnection, row: &ChapterRow, done: &str) -> ApiResult<Response> {
    let data = render::detail(conn, &st.core.media, row).await?;
    let text = format!("Chapter \"{}\" {done} successfully.", row.title);
    Ok(envelope::ok_with(&Message::general(text), &data))
}

/// `POST chapters/`: a new draft chapter of the comic `comic`.
///
/// # Errors
/// 400 without `comic` or for refused fields; 404 "Comic not found."; 403
/// for a caller who does not edit the comic.
pub async fn create(State(st): State<ComicsState>, user: AuthUser, req: Request) -> ApiResult<Response> {
    let (body, _) = read_files(req, &[]).await?;
    let comic_id = form::comic_value(&body).map(platform::py::to_str).ok_or_else(|| ApiError::bad(COMIC_REQUIRED))?;
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let comic = access::live_comic(&mut conn, &comic_id)
        .await?
        .ok_or_else(|| ApiError::NotFoundText(COMIC_NOT_FOUND.into()))?;
    if !viewer.edits(&mut conn, &comic).await? {
        return Err(ApiError::Forbidden("You do not have permission to add a chapter to this comic.".into()));
    }
    form::known_only(&body)?;
    let owner = Owner { uploads: &st.uploads, media: &st.core.media, user_id: user.id() };
    let f = form::read(&body, true, owner, None).await.map_err(Errors::into_general_error)?;
    let (id, now) = (uuid::Uuid::new_v4().to_string(), now_micros());
    let mut tx = st.core.pool.begin().await?;
    store::insert(&mut tx, &id, &comic.id, &f, user.id(), now).await.map_err(refused)?;
    let mut row = render::chapter_row(&mut tx, &id).await?;
    tx.commit().await?;
    (row.created_at, row.updated_at) = (now, now);
    answer(&st, &mut conn, &row, "created").await
}

/// Whether a comic `id` exists, deleted or not (DRF's related field).
async fn comic_exists(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<bool> {
    let (found,): (bool,) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM comic WHERE id = ?)").bind(id).fetch_one(&mut *conn).await?;
    Ok(found)
}

/// `PATCH chapters/{id}/`: the fields sent.
///
/// # Errors
/// 404 "Chapter not found."; 403 for a caller who does not edit the comic;
/// 400 for an archived chapter, refused fields, a taken number or another
/// comic.
pub async fn patch(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let (chapter, comic) =
        access::live_chapter(&mut conn, &id).await?.ok_or_else(|| ApiError::NotFoundText(CHAPTER_NOT_FOUND.into()))?;
    if !viewer.edits(&mut conn, &comic).await? {
        return Err(ApiError::Forbidden("You do not have permission to edit this chapter.".into()));
    }
    if chapter.is_archived() {
        return Err(ApiError::bad(CHAPTER_ARCHIVED));
    }
    let (body, _) = read_files(req, &[]).await?;
    form::known_only(&body)?;
    let row = render::chapter_row(&mut conn, &chapter.id).await?;
    let owner = Owner { uploads: &st.uploads, media: &st.core.media, user_id: user.id() };
    let f =
        form::read(&body, false, owner, row.cover_image_key.as_deref()).await.map_err(Errors::into_general_error)?;
    if let Some(other) = f.comic.as_deref().filter(|c| *c != comic.id) {
        if !comic_exists(&mut conn, other).await? {
            let mut e = Errors::default();
            e.add("comic", no_such_pk(other));
            return Err(e.into_general_error());
        }
        let number = match f.chapter_number {
            Some(n) => n,
            None => number::read(&json!(row.chapter_number)).unwrap_or_default(),
        };
        if store::live_number(&mut conn, other, number, &chapter.id).await? {
            return Err(number_taken().into_general_error());
        }
        return Err(ApiError::bad_fields(Map::from_iter([("comic".to_owned(), Value::from(COMIC_FIXED))])));
    }
    let now = now_micros();
    let mut tx = st.core.pool.begin().await?;
    store::update(&mut tx, &chapter.id, &comic.id, &row.title, &f, user.id(), now).await.map_err(refused)?;
    let mut row = render::chapter_row(&mut tx, &chapter.id).await?;
    tx.commit().await?;
    row.updated_at = now;
    answer(&st, &mut conn, &row, "updated").await
}

/// `DELETE chapters/{id}/`: `{id}`; the chapter and its pages leave every
/// list.
///
/// # Errors
/// 404 "Chapter not found."; 403 unless the caller created the comic or
/// is Admins.
pub async fn remove(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let (chapter, comic) =
        access::live_chapter(&mut conn, &id).await?.ok_or_else(|| ApiError::NotFoundText(CHAPTER_NOT_FOUND.into()))?;
    if !viewer.creator_or_admin(&comic) {
        return Err(ApiError::Forbidden("Only the comic creator can delete this chapter.".into()));
    }
    drop(conn);
    let mut tx = st.core.pool.begin().await?;
    store::soft_delete(&mut tx, &chapter.id, user.id(), now_micros()).await?;
    tx.commit().await?;
    let text = format!("Chapter \"{}\" deleted successfully.", chapter.title);
    Ok(envelope::ok_with(&Message::general(text), &json!({"id": chapter.id})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_number_is_the_serializers_error() {
        let text = format!("{:?}", refused(WriteError::Taken));
        assert!(text.contains(store::NUMBER_TAKEN), "{text}");
    }

    #[test]
    fn texts_match_django() {
        assert_eq!(COMIC_REQUIRED, "comic is required.");
        assert_eq!(COMIC_FIXED, "Chapter parent comic cannot be modified.");
    }
}
