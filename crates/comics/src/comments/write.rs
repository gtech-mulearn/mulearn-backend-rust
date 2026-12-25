//! Comment writes (Django `ComicCommentCreateAPI`, `ChapterCommentCreateAPI`,
//! `CommentDetailAPI`).
//!
//! - A create needs a login, a live comic or chapter the caller sees
//!   (H-Q8, W4-MUC-2, W4-MUC-9) and a free slot of the account's comment
//!   limit (W4-MUC-4); it adds one to the comic's count in the same
//!   transaction.
//! - Only the author edits or deletes a comment; a delete is soft and takes
//!   one off the count, not below 0 (W4-MUC-12).
//! - Bodies follow the strict serializers: other keys are "Unknown field.".

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors};
use platform::time::{drf_datetime, now_micros};
use serde_json::json;
use sqlx::MySqlConnection;

use super::list::{CHAPTER_NOT_FOUND, COMIC_NOT_FOUND};
use super::{live_comment, soft_delete};
use crate::ComicsState;
use crate::access::{Viewer, live_chapter, live_comic};
use crate::users;

/// The longest comment (Django `max_length=2000`).
pub const MAX_MESSAGE: usize = 2000;

/// Django's text for a comment id that names nothing changeable.
pub const COMMENT_NOT_FOUND: &str = "Comment not found";

const MESSAGE: CharSpec = CharSpec::text(MAX_MESSAGE);
const PARENT: CharSpec = CharSpec { max_length: None, allow_null: true, allow_blank: false, trim: true };

/// Where a new comment goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// On the comic itself.
    Comic(String),
    /// On a chapter (of the comic).
    Chapter(String),
}

/// The comment a reply names.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Parent {
    /// Its comic.
    pub comic_id: String,
    /// Its chapter, if any.
    pub chapter_id: Option<String>,
    /// Its own parent, if it is a reply.
    pub parent_id: Option<String>,
    /// Whether it is deleted.
    pub deleted: bool,
}

/// Why `parent` cannot take a reply at `place`, in Django's order; `None`
/// when it can.
///
/// ```
/// use comics::comments::write::{Parent, Place, parent_refusal};
/// let p = Parent { comic_id: "c".into(), chapter_id: None, parent_id: None, deleted: false };
/// assert_eq!(parent_refusal(&p, &Place::Comic("c".into())), None);
/// assert_eq!(parent_refusal(&p, &Place::Comic("d".into())), Some("Parent comment does not belong to this comic"));
/// assert_eq!(parent_refusal(&p, &Place::Chapter("h".into())), Some("Parent comment does not belong to this chapter"));
/// ```
pub fn parent_refusal(parent: &Parent, place: &Place) -> Option<&'static str> {
    if parent.parent_id.is_some() {
        return Some("Replies can only be made to top-level comments");
    }
    match place {
        Place::Comic(comic) if parent.comic_id != *comic => Some("Parent comment does not belong to this comic"),
        Place::Chapter(chapter) if parent.chapter_id.as_deref() != Some(chapter) => {
            Some("Parent comment does not belong to this chapter")
        }
        _ if parent.deleted => Some("Cannot reply to a deleted comment"),
        Place::Comic(_) if parent.chapter_id.is_some() => {
            Some("Replies to chapter comments must use the chapter endpoint")
        }
        _ => None,
    }
}

/// One `message.<field>` error.
fn field_error(field: &str, text: &str) -> ApiError {
    let mut e = Errors::default();
    e.add(field, text);
    e.into_message_error()
}

/// The checked `message` (trimmed) and `parent_id` of a create body, or
/// the serializer's errors in `message`.
///
/// # Errors
/// 400 with the field errors.
pub fn create_fields(body: &Body) -> ApiResult<(String, Option<String>)> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&["message", "parent_id"])) {
        return Err(e.into_message_error());
    }
    let mut e = Errors::default();
    let message = body.char("message", &MESSAGE, true).map_err(|t| e.add("message", t)).ok().flatten();
    let parent = body.char("parent_id", &PARENT, false).map_err(|t| e.add("parent_id", t)).ok().flatten();
    match message {
        Some(message) if e.is_empty() => Ok((message, parent)),
        _ => Err(e.into_message_error()),
    }
}

/// The checked `message` of an edit body (Django `CommentUpdateSerializer`).
///
/// # Errors
/// 400 with the field errors.
pub fn edit_message(body: &Body) -> ApiResult<String> {
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&["message"])) {
        return Err(e.into_message_error());
    }
    body.char("message", &MESSAGE, true)
        .map_err(|t| field_error("message", &t))?
        .ok_or_else(|| field_error("message", platform::form::REQUIRED))
}

/// Refuses a reply to `parent_id` at `place`, as Django's `message.parent_id`.
async fn check_parent(conn: &mut MySqlConnection, parent_id: &str, place: &Place) -> ApiResult<()> {
    let parent: Option<Parent> = sqlx::query_as(
        "SELECT comic_id, chapter_id, parent_id, deleted_at IS NOT NULL AS deleted FROM comic_comment WHERE id = ?",
    )
    .bind(parent_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(parent) = parent else { return Err(field_error("parent_id", "Parent comment not found")) };
    parent_refusal(&parent, place).map_or(Ok(()), |t| Err(field_error("parent_id", t)))
}

/// Writes the comment, counts it and answers with it.
async fn create(
    st: &ComicsState,
    user: &AuthUser,
    comic_id: String,
    place: Place,
    bytes: (HeaderMap, Bytes),
) -> ApiResult<Response> {
    let body = Body::parse(&bytes.0, &bytes.1)?;
    let (message, parent_id) = create_fields(&body)?;
    let mut tx = st.core.pool.begin().await?;
    if let Some(parent) = &parent_id {
        check_parent(&mut tx, parent, &place).await?;
    }
    let chapter_id = match &place {
        Place::Chapter(id) => Some(id.clone()),
        Place::Comic(_) => None,
    };
    let (id, now) = (uuid::Uuid::new_v4().to_string(), now_micros());
    sqlx::query(
        "INSERT INTO comic_comment (id, comic_id, chapter_id, parent_id, user_id, message, updated_by, updated_at, \
         created_by, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&comic_id)
    .bind(&chapter_id)
    .bind(&parent_id)
    .bind(user.id())
    .bind(&message)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE comic SET comment_count = comment_count + 1 WHERE id = ?")
        .bind(&comic_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let mut conn = st.core.pool.acquire().await?;
    let author = users::with_pictures(&mut conn, &st.core.media, &[user.id()]).await?.remove(user.id());
    let shown = json!({
        "id": id, "comic_id": comic_id, "chapter_id": chapter_id, "parent_id": parent_id, "user": author,
        "message": message, "is_edited": false, "created_at": drf_datetime(now), "updated_at": drf_datetime(now),
    });
    Ok(envelope::ok_with(&Message::general("Comment created successfully"), &shown))
}

/// `POST comments/comic/{id}/create/`: "Comment created successfully" and the comment.
///
/// # Errors
/// 429 past the limit; 404 "Comic not found" for a missing or hidden
/// comic; 400 with field errors in `message`.
pub async fn on_comic(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.comments.check(user.id())?;
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let not_found = || ApiError::NotFoundText(COMIC_NOT_FOUND.into());
    let comic = live_comic(&mut conn, &id).await?.ok_or_else(not_found)?;
    if !viewer.sees(&mut conn, &comic).await? {
        return Err(not_found());
    }
    drop(conn);
    create(&st, &user, comic.id.clone(), Place::Comic(comic.id), (headers, bytes)).await
}

/// `POST comments/chapter/{id}/create/`: as [`on_comic`], on a chapter.
///
/// # Errors
/// 429 past the limit; 404 "Chapter not found" for a missing, deleted or
/// hidden chapter; 400 with field errors in `message`.
pub async fn on_chapter(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.comments.check(user.id())?;
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let not_found = || ApiError::NotFoundText(CHAPTER_NOT_FOUND.into());
    let (chapter, comic) = live_chapter(&mut conn, &id).await?.ok_or_else(not_found)?;
    if !viewer.sees_chapter(&mut conn, &comic, &chapter).await? {
        return Err(not_found());
    }
    drop(conn);
    create(&st, &user, comic.id, Place::Chapter(chapter.id), (headers, bytes)).await
}

/// `PATCH comments/{id}/`: the author's new text; "Comment updated successfully".
///
/// # Errors
/// 404 "Comment not found"; 400 for a deleted comment or a bad body; 403
/// for anyone but the author.
pub async fn edit(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let target = live_comment(&mut tx, &id).await?.ok_or_else(|| ApiError::NotFoundText(COMMENT_NOT_FOUND.into()))?;
    if target.deleted {
        return Err(ApiError::bad("Cannot edit a deleted comment"));
    }
    if target.user_id != user.id() {
        return Err(ApiError::Forbidden("You can only edit your own comments".into()));
    }
    let message = edit_message(&Body::parse(&headers, &bytes)?)?;
    let now = now_micros();
    sqlx::query("UPDATE comic_comment SET message = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&message)
        .bind(user.id())
        .bind(now)
        .bind(&target.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let shown = json!({"id": target.id, "message": message, "is_edited": true, "updated_at": drf_datetime(now)});
    Ok(envelope::ok_with(&Message::general("Comment updated successfully"), &shown))
}

/// `DELETE comments/{id}/`: the author's soft delete; "Comment deleted successfully".
///
/// # Errors
/// 404 "Comment not found"; 400 when already deleted; 403 for anyone but
/// the author.
pub async fn remove(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let target = live_comment(&mut tx, &id).await?.ok_or_else(|| ApiError::NotFoundText(COMMENT_NOT_FOUND.into()))?;
    if target.deleted {
        return Err(ApiError::bad("Comment has already been deleted"));
    }
    if target.user_id != user.id() {
        return Err(ApiError::Forbidden("You can only delete your own comments".into()));
    }
    soft_delete(&mut tx, &target, user.id(), now_micros()).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Comment deleted successfully"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn body(v: &Value) -> Body {
        Body::from_json(v.as_object().unwrap().clone())
    }

    fn general_fields(err: ApiError) -> Value {
        let ApiError::BadRequest { message, .. } = err else { panic!("not a 400") };
        Value::Object(message.extra)
    }

    #[test]
    fn create_fields_trim_and_default_the_parent() {
        assert_eq!(create_fields(&body(&json!({"message": "  hi "}))).unwrap(), ("hi".into(), None));
        let got = create_fields(&body(&json!({"message": "x", "parent_id": "p1"}))).unwrap();
        assert_eq!(got, ("x".into(), Some("p1".into())));
        assert_eq!(create_fields(&body(&json!({"message": "x", "parent_id": null}))).unwrap().1, None);
    }

    #[test]
    fn create_fields_refuse_like_drf() {
        let e = general_fields(create_fields(&body(&json!({}))).unwrap_err());
        assert_eq!(e, json!({"message": ["This field is required."]}));
        let e = general_fields(create_fields(&body(&json!({"message": "   ", "parent_id": ""}))).unwrap_err());
        assert_eq!(
            e,
            json!({"message": ["This field may not be blank."], "parent_id": ["This field may not be blank."]})
        );
        let long = "x".repeat(MAX_MESSAGE + 1);
        let e = general_fields(create_fields(&body(&json!({"message": long}))).unwrap_err());
        assert_eq!(e["message"][0], "Ensure this field has no more than 2000 characters.");
        let e = general_fields(create_fields(&body(&json!({"message": "x", "user_id": "u"}))).unwrap_err());
        assert_eq!(e, json!({"user_id": ["Unknown field."]}));
    }

    #[test]
    fn edit_message_takes_only_message() {
        assert_eq!(edit_message(&body(&json!({"message": " new "}))).unwrap(), "new");
        let e = general_fields(edit_message(&body(&json!({"message": "x", "parent_id": "p"}))).unwrap_err());
        assert_eq!(e, json!({"parent_id": ["Unknown field."]}));
        let e = general_fields(edit_message(&body(&json!({}))).unwrap_err());
        assert_eq!(e, json!({"message": ["This field is required."]}));
    }

    #[test]
    fn parent_refusals_follow_djangos_order() {
        let top = Parent { comic_id: "c".into(), chapter_id: Some("h".into()), parent_id: None, deleted: true };
        let reply = Parent { parent_id: Some("x".into()), ..top.clone() };
        assert_eq!(
            parent_refusal(&reply, &Place::Chapter("h".into())),
            Some("Replies can only be made to top-level comments")
        );
        assert_eq!(parent_refusal(&top, &Place::Chapter("h".into())), Some("Cannot reply to a deleted comment"));
        assert_eq!(parent_refusal(&top, &Place::Comic("c".into())), Some("Cannot reply to a deleted comment"));
        let live = Parent { deleted: false, ..top };
        assert_eq!(parent_refusal(&live, &Place::Chapter("h".into())), None);
        assert_eq!(
            parent_refusal(&live, &Place::Comic("c".into())),
            Some("Replies to chapter comments must use the chapter endpoint")
        );
    }
}
