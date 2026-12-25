//! A comic's genres (`ComicGenreListView`, `ComicGenreDetailView`): the
//! creator, an editor or Admins assign and remove them.
//!
//! | Route (`muComics/comics/{comic_id}/genres/…`) | Methods | Access |
//! |---|---|---|
//! | `` | POST | creator, editor or Admins |
//! | `{link_id}/` | DELETE | creator, editor or Admins |
//!
//! - A login is required (Django `CustomizePermission`).
//! - Only an active genre may be assigned, once per comic; removing a
//!   genre deletes the link row, as Django.

use axum::Router;
use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{delete, post};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, CharSpec, Errors};
use serde_json::json;
use sqlx::MySqlConnection;

use crate::access::{Comic, Viewer, live_comic};
use crate::comic::{body, not_found, strict};
use crate::{ComicsState, PREFIX};

/// Django's refusal for a caller who may not change the comic's genres.
pub const REFUSED: &str = "Only the comic creator, assigned editor, or an Admin can manage genres for this comic.";

/// Django's answer when a concurrent request assigned the genre first.
pub const RACED: &str = "This genre is already assigned to this comic.";

/// `genre_id`: any text, no null or blank.
const GENRE_ID: CharSpec = CharSpec { max_length: None, allow_null: false, allow_blank: false, trim: true };

/// The routes of a comic's genre links.
pub(crate) fn routes() -> Router<ComicsState> {
    let at = |rest: &str| format!("{PREFIX}/comics/{{comic_id}}/genres/{rest}");
    Router::new().route(&at(""), post(assign)).route(&at("{link_id}/"), delete(unassign))
}

/// A genre's reply fields.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
struct Genre {
    id: String,
    name: String,
    slug: String,
    is_active: bool,
}

/// Whether the caller may change `comic`'s genres: its creator, an editor
/// or Admins (Django `can_edit_comic` or the Admin role).
async fn manages(conn: &mut MySqlConnection, viewer: &Viewer, comic: &Comic) -> ApiResult<()> {
    if viewer.is_admin() || viewer.edits(conn, comic).await? {
        return Ok(());
    }
    Err(ApiError::Forbidden(REFUSED.into()))
}

/// Why the genre `found` cannot be assigned to the comic (`linked`: it
/// already is), for the id `id` sent; `None` when it can.
///
/// ```
/// use comics::genre_links::refusal;
/// assert_eq!(refusal("g", None, false), Some("Genre with id 'g' not found.".into()));
/// assert_eq!(refusal("g", Some(false), false), Some("Cannot assign an inactive genre.".into()));
/// assert_eq!(refusal("g", Some(true), true), Some("This genre is already assigned to the comic.".into()));
/// assert_eq!(refusal("g", Some(true), false), None);
/// ```
pub fn refusal(id: &str, active: Option<bool>, linked: bool) -> Option<String> {
    match active {
        None => Some(format!("Genre with id '{id}' not found.")),
        Some(false) => Some("Cannot assign an inactive genre.".into()),
        Some(true) if linked => Some("This genre is already assigned to the comic.".into()),
        Some(true) => None,
    }
}

/// The genre an assign's `body` names (`ComicGenreAssignSerializer`,
/// strict), checked against the comic `comic_id`.
async fn read_genre(conn: &mut MySqlConnection, body: &Body, comic_id: &str) -> ApiResult<Genre> {
    strict(body, &["genre_id"])?;
    let mut e = Errors::default();
    match body.char("genre_id", &GENRE_ID, true) {
        Ok(Some(id)) => {
            let genre: Option<Genre> = sqlx::query_as("SELECT id, name, slug, is_active FROM genre WHERE id = ?")
                .bind(&id)
                .fetch_optional(&mut *conn)
                .await?;
            let linked = match &genre {
                Some(g) if g.is_active => {
                    let (found,): (bool,) = sqlx::query_as(
                        "SELECT EXISTS (SELECT 1 FROM comic_genre_link WHERE comic_id = ? AND genre_id = ?)",
                    )
                    .bind(comic_id)
                    .bind(&g.id)
                    .fetch_one(&mut *conn)
                    .await?;
                    found
                }
                _ => false,
            };
            match (refusal(&id, genre.as_ref().map(|g| g.is_active), linked), genre) {
                (None, Some(genre)) => return Ok(genre),
                (why, _) => e.add("genre_id", why.unwrap_or_default()),
            }
        }
        Ok(None) => e.add("genre_id", platform::form::REQUIRED),
        Err(m) => e.add("genre_id", m),
    }
    Err(e.into_general_error())
}

/// `POST comics/{comic_id}/genres/`: assigns an active genre.
///
/// # Errors
/// 400 for a missing comic or a refused genre; 403 for a caller who may
/// not manage the comic's genres.
pub async fn assign(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(comic_id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let Some(comic) = live_comic(&mut conn, &comic_id).await? else { return Err(not_found()) };
    manages(&mut conn, &viewer, &comic).await?;
    let body = body(req).await?;
    let genre = read_genre(&mut conn, &body, &comic.id).await?;
    let link_id = uuid::Uuid::new_v4().to_string();
    let done = sqlx::query(
        "INSERT INTO comic_genre_link (id, comic_id, genre_id, created_by, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&link_id)
    .bind(&comic.id)
    .bind(&genre.id)
    .bind(user.id())
    .bind(platform::time::now_micros())
    .execute(&mut *conn)
    .await;
    if let Err(e) = done {
        if e.as_database_error().is_some_and(sqlx::error::DatabaseError::is_unique_violation) {
            return Err(ApiError::bad(RACED));
        }
        return Err(e.into());
    }
    let message =
        Message::general(format!("Genre \"{}\" assigned to comic \"{}\" successfully.", genre.name, comic.title));
    let data = json!({"link_id": link_id, "genre": {"id": genre.id, "name": genre.name, "slug": genre.slug}});
    Ok(envelope::ok_with(&message, &data))
}

/// `DELETE comics/{comic_id}/genres/{link_id}/`: removes a genre link.
///
/// # Errors
/// 400 for a missing comic or link; 403 for a caller who may not manage
/// the comic's genres.
pub async fn unassign(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path((comic_id, link_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let viewer = Viewer::of(&st.core, Some(&user)).await?;
    let mut conn = st.core.pool.acquire().await?;
    let Some(comic) = live_comic(&mut conn, &comic_id).await? else {
        return Err(ApiError::bad(format!("Comic {comic_id} not found.")));
    };
    manages(&mut conn, &viewer, &comic).await?;
    let name: Option<String> = sqlx::query_scalar(
        "SELECT g.name FROM comic_genre_link l JOIN genre g ON g.id = l.genre_id WHERE l.id = ? AND l.comic_id = ?",
    )
    .bind(&link_id)
    .bind(&comic.id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(name) = name else { return Err(ApiError::bad("Genre link not found for this comic.")) };
    sqlx::query("DELETE FROM comic_genre_link WHERE id = ?").bind(&link_id).execute(&mut *conn).await?;
    let message = Message::general(format!("Genre \"{name}\" removed from comic \"{}\" successfully.", comic.title));
    Ok(envelope::ok_with(&message, &json!({"link_id": link_id})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_genre_names_the_id_sent() {
        assert_eq!(refusal("x'y", None, true).as_deref(), Some("Genre with id 'x'y' not found."));
        let body = Body::from_json(serde_json::json!({"genre_id": " g ", "b": ""}).as_object().unwrap().clone());
        assert_eq!(body.char("genre_id", &GENRE_ID, true), Ok(Some("g".into())), "trimmed");
        assert_eq!(body.char("b", &GENRE_ID, true), Err(platform::form::BLANK.into()));
    }
}
