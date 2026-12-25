//! `POST comics/`, `PATCH comics/{comic_id}/` and `DELETE comics/{comic_id}/`
//! (`ComicListCreateView.post`, `ComicDetailView.patch`, `.delete`).
//!
//! - Create: Admins only; the comic belongs to the account `creator_muid`
//!   names, the Admin is its last editor.
//! - Edit: the creator or an editor, never an archived comic; only the
//!   fields sent change, the slug with the title (W4-MUC-8).
//! - Delete: the creator or Admins (H-Q5); soft, so the comic and
//!   everything under it leave every list (W4-MUC-9).
//! - A login is optional on these routes (a refused token is 403/1000);
//!   without one Django answers 403 "Authentication credentials were not
//!   provided.".

use axum::extract::{Path, Request, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::{AuthUser, MaybeUserStrict};
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::sql::Arg;
use serde_json::json;
use sqlx::MySqlConnection;

use super::form::{self, Fields};
use super::render::{self, Row};
use super::{NO_LOGIN, not_found};
use crate::ComicsState;
use crate::access::{self, Viewer};
use crate::slug::{self, Table};
use crate::status::Status;

/// The caller, or Django's 403 for a write without a login.
///
/// # Errors
/// 403 "Authentication credentials were not provided.".
pub fn logged_in(user: Option<AuthUser>) -> ApiResult<AuthUser> {
    user.ok_or_else(|| ApiError::Forbidden(NO_LOGIN.into()))
}

/// Inserts the comic `id` from `f`, made by the Admin `by`, retrying once
/// when a concurrent write took its slug.
async fn insert(conn: &mut MySqlConnection, id: &str, f: &Fields, by: &str, now: NaiveDateTime) -> ApiResult<()> {
    let title = f.title.as_deref().unwrap_or_default();
    let mut retried = false;
    loop {
        let slug = slug::unique(conn, Table::Comic, title, id).await?;
        let done = sqlx::query(
            "INSERT INTO comic (id, title, slug, description, cover_image_key, status, like_count, comment_count, \
             bookmark_count, updated_by, updated_at, created_by, created_at) \
             VALUES (?, ?, ?, ?, ?, 'draft', 0, 0, 0, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(title)
        .bind(&slug)
        .bind(f.description.clone().flatten())
        .bind(f.cover_image_key.clone().flatten())
        .bind(by)
        .bind(now)
        .bind(f.creator.as_deref())
        .bind(now)
        .execute(&mut *conn)
        .await;
        match done {
            Err(e) if !retried && slug::is_slug_clash(&e) => retried = true,
            other => return Ok(other.map(|_| ())?),
        }
    }
}

/// `POST comics/`: a new draft, for Admins.
///
/// # Errors
/// 403 without a login or without Admins; 400 for a refused field.
pub async fn create(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    req: Request,
) -> ApiResult<Response> {
    let user = logged_in(user)?;
    if !Viewer::of(&st.core, Some(&user)).await?.is_admin() {
        return Err(ApiError::Forbidden("Only admins can create comics.".into()));
    }
    let body = super::body(req).await?;
    let mut conn = st.core.pool.acquire().await?;
    let f = form::read(&st, &mut conn, &body, user.id(), None).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = platform::time::now_micros();
    insert(&mut conn, &id, &f, user.id(), now).await?;
    let detail = render::detail(&mut conn, &id).await?.ok_or_else(not_found)?.made_at(now);
    let message = Message::general(format!("Comic \"{}\" created successfully.", f.title.unwrap_or_default()));
    Ok(envelope::ok_with(&message, &detail))
}

/// The `SET` list and values of an edit of `row` by `by`, with `slug` the
/// new slug when the title changed.
///
/// ```
/// use comics::comic::form::Fields;
/// use comics::comic::write::changes;
/// let at = chrono::NaiveDateTime::default();
/// let f = Fields { title: Some("New".into()), cover_image_key: Some(None), ..Fields::default() };
/// let (sql, args) = changes(&f, Some("new"), "u1", at);
/// assert_eq!(sql, "title = ?, slug = ?, cover_image_key = ?, updated_by = ?, updated_at = ?");
/// assert_eq!(args.len(), 5);
/// ```
pub fn changes(f: &Fields, slug: Option<&str>, by: &str, now: NaiveDateTime) -> (String, Vec<Arg>) {
    let mut set = Vec::new();
    let mut args = Vec::new();
    if let Some(title) = &f.title {
        set.push("title = ?");
        args.push(Arg::Str(title.clone()));
    }
    if let Some(slug) = slug {
        set.push("slug = ?");
        args.push(Arg::Str(slug.to_owned()));
    }
    if let Some(d) = &f.description {
        set.push("description = ?");
        args.push(Arg::MaybeStr(d.clone()));
    }
    if let Some(c) = &f.cover_image_key {
        set.push("cover_image_key = ?");
        args.push(Arg::MaybeStr(c.clone()));
    }
    set.extend(["updated_by = ?", "updated_at = ?"]);
    args.extend([Arg::Str(by.to_owned()), Arg::Time(now)]);
    (set.join(", "), args)
}

/// Writes the edit `f` of `row`, retrying once when a concurrent write
/// took the new slug.
async fn apply(conn: &mut MySqlConnection, row: &Row, f: &Fields, by: &str, now: NaiveDateTime) -> ApiResult<()> {
    let renamed = f.title.as_deref().filter(|t| *t != row.title);
    let mut retried = false;
    loop {
        let slug = match renamed {
            Some(title) => Some(slug::unique(conn, Table::Comic, title, &row.id).await?),
            None => None,
        };
        let (set, mut args) = changes(f, slug.as_deref(), by, now);
        args.push(Arg::Str(row.id.clone()));
        match platform::sql::execute(conn, format!("UPDATE comic SET {set} WHERE id = ?"), args).await {
            Err(e) if !retried && slug::is_slug_clash(&e) => retried = true,
            other => return Ok(other.map(|_| ())?),
        }
    }
}

/// `PATCH comics/{comic_id}/`: the creator or an editor changes the fields sent.
///
/// # Errors
/// 403 without a login or for anyone else; 400 for a missing or archived
/// comic or a refused field.
pub async fn update(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let user = logged_in(user)?;
    let mut conn = st.core.pool.acquire().await?;
    let row = render::find(&mut conn, &id).await?.ok_or_else(not_found)?;
    let comic = row.comic();
    if !Viewer::new(Some(user.id()), false).edits(&mut conn, &comic).await? {
        return Err(ApiError::Forbidden("You do not have permission to edit this comic.".into()));
    }
    if comic.status() == Status::Archived {
        return Err(ApiError::bad("Archived comics cannot be edited."));
    }
    let body = super::body(req).await?;
    let f = form::read(&st, &mut conn, &body, user.id(), Some(&row)).await?;
    let now = platform::time::now_micros();
    apply(&mut conn, &row, &f, user.id(), now).await?;
    let detail = render::detail(&mut conn, &id).await?.ok_or_else(not_found)?.changed_at(now);
    let title = f.title.unwrap_or(row.title);
    Ok(envelope::ok_with(&Message::general(format!("Comic \"{title}\" updated successfully.")), &detail))
}

/// `DELETE comics/{comic_id}/`: the creator or Admins hide the comic.
///
/// # Errors
/// 403 without a login or for anyone else; 400 for a missing comic.
pub async fn remove(
    State(st): State<ComicsState>,
    MaybeUserStrict(user): MaybeUserStrict,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let user = logged_in(user)?;
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let comic = access::live_comic(&mut conn, &id).await?.ok_or_else(not_found)?;
    if !viewer.creator_or_admin(&comic) {
        return Err(ApiError::Forbidden("Only the comic creator can delete this comic.".into()));
    }
    let now = platform::time::now_micros();
    sqlx::query(
        "UPDATE comic SET deleted_at = ?, deleted_by = ?, updated_by = ?, updated_at = ? \
         WHERE id = ? AND deleted_at IS NULL",
    )
    .bind(now)
    .bind(user.id())
    .bind(user.id())
    .bind(now)
    .bind(&comic.id)
    .execute(&mut *conn)
    .await?;
    let message = Message::general(format!("Comic \"{}\" deleted successfully.", comic.title));
    Ok(envelope::ok_with(&message, &json!({"id": comic.id})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_edit_only_stamps() {
        let (sql, args) = changes(&Fields::default(), None, "u", NaiveDateTime::default());
        assert_eq!(sql, "updated_by = ?, updated_at = ?");
        assert_eq!(args[0], Arg::Str("u".into()));
    }

    #[test]
    fn a_null_description_is_written_as_null() {
        let f = Fields { description: Some(None), ..Fields::default() };
        let (sql, args) = changes(&f, None, "u", NaiveDateTime::default());
        assert!(sql.starts_with("description = ?"));
        assert_eq!(args[0], Arg::MaybeStr(None));
    }

    #[test]
    fn no_login_is_djangos_403() {
        let Err(ApiError::Forbidden(text)) = logged_in(None) else { panic!("403") };
        assert_eq!(text, NO_LOGIN);
    }
}
