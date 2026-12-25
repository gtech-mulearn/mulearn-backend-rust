//! Comments on comics and chapters (`api/muComics/comment/comment_views.py`).
//!
//! | Route (`muComics/comments/…`) | Methods | Access |
//! |---|---|---|
//! | `comic/{id}/list/`, `chapter/{id}/list/` | GET | anyone who sees the comic or chapter; a refused token reads as anonymous |
//! | `comic/{id}/create/`, `chapter/{id}/create/` | POST | a login that sees it, [`crate::COMMENTS_PER_MINUTE`] |
//! | `{id}/` | PATCH, DELETE | the comment's author |
//!
//! - Lists and creates need a comic, and a chapter, the caller sees
//!   (H-Q8, W4-MUC-2); a deleted comic or chapter hides its comments
//!   (W4-MUC-9). A comic's list leaves out comments of chapters the caller
//!   does not see (W4-MUC-18).
//! - A deleted comment still listed for its live replies shows
//!   "[deleted]" and no author (W4-MUC-2).
//! - Creates are limited per account (W4-MUC-4).
//! - `comic.comment_count` moves as Django moves it (W4-MUC-12): +1 per
//!   create, −1 (not below 0) per delete, replies included.

pub mod list;
pub mod write;

use std::collections::HashMap;

use axum::Router;
use axum::routing::{get, patch, post};
use chrono::NaiveDateTime;
use platform::media::MediaStore;
use platform::time::drf_datetime;
use serde::Serialize;
use sqlx::MySqlConnection;

use crate::users::{self, WithPicture};
use crate::{ComicsState, PREFIX};

/// The columns of a [`Row`] from the table aliased `cc`.
pub(crate) const COLUMNS: &str = "cc.id, cc.comic_id, cc.chapter_id, cc.parent_id, cc.user_id, cc.message, cc.deleted_at, cc.created_at, \
     cc.updated_at";

/// What a deleted comment shows in place of its text.
pub const DELETED_TEXT: &str = "[deleted]";

/// One `comic_comment` row.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub(crate) struct Row {
    pub id: String,
    pub comic_id: String,
    pub chapter_id: Option<String>,
    pub parent_id: Option<String>,
    pub user_id: String,
    pub message: String,
    pub deleted_at: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// A reply as the lists show it (Django `CommentReplySerializer`).
#[derive(Debug, Serialize)]
pub(crate) struct Reply {
    id: String,
    parent_id: String,
    user: Option<WithPicture>,
    message: String,
    is_edited: bool,
    is_deleted: bool,
    is_owner: bool,
    created_at: String,
    updated_at: String,
}

/// A top-level comment with its live replies (Django `CommentListSerializer`).
#[derive(Debug, Serialize)]
pub(crate) struct Shown {
    id: String,
    comic_id: String,
    chapter_id: Option<String>,
    parent_id: Option<String>,
    user: Option<WithPicture>,
    message: String,
    is_edited: bool,
    is_deleted: bool,
    is_owner: bool,
    reply_count: usize,
    replies: Vec<Reply>,
    created_at: String,
    updated_at: String,
}

/// Django's `is_edited`: changed after it was made.
///
/// ```
/// use chrono::NaiveDate;
/// let at = |s| NaiveDate::from_ymd_opt(2026, 1, 1).unwrap().and_hms_opt(0, 0, s).unwrap();
/// assert!(comics::comments::is_edited(at(0), at(1)));
/// assert!(!comics::comments::is_edited(at(1), at(1)));
/// ```
pub fn is_edited(created_at: NaiveDateTime, updated_at: NaiveDateTime) -> bool {
    updated_at > created_at
}

/// The text a list shows for a comment: [`DELETED_TEXT`] once deleted.
///
/// ```
/// assert_eq!(comics::comments::shown_text(true, "hi"), "[deleted]");
/// assert_eq!(comics::comments::shown_text(false, "hi"), "hi");
/// ```
pub fn shown_text(deleted: bool, message: &str) -> &str {
    if deleted { DELETED_TEXT } else { message }
}

impl Row {
    fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }

    /// The author to show: none once deleted (W4-MUC-2).
    fn author(&self, users: &HashMap<String, WithPicture>) -> Option<WithPicture> {
        if self.is_deleted() { None } else { users.get(&self.user_id).cloned() }
    }

    fn reply(self, users: &HashMap<String, WithPicture>, viewer: Option<&str>) -> Reply {
        Reply {
            user: self.author(users),
            message: shown_text(self.is_deleted(), &self.message).to_owned(),
            is_edited: is_edited(self.created_at, self.updated_at),
            is_deleted: self.is_deleted(),
            is_owner: viewer == Some(self.user_id.as_str()),
            created_at: drf_datetime(self.created_at),
            updated_at: drf_datetime(self.updated_at),
            parent_id: self.parent_id.unwrap_or_default(),
            id: self.id,
        }
    }
}

/// The top-level comments `tops` with their live replies, oldest reply
/// first, and their authors: two queries and one batch of picture lookups
/// for the page.
pub(crate) async fn render(
    conn: &mut MySqlConnection,
    media: &MediaStore,
    viewer: Option<&str>,
    tops: Vec<Row>,
) -> sqlx::Result<Vec<Shown>> {
    let ids: Vec<&str> = tops.iter().map(|r| r.id.as_str()).collect();
    let sql = format!(
        "SELECT {COLUMNS} FROM comic_comment cc WHERE cc.parent_id IN ({{ids}}) AND cc.deleted_at IS NULL \
         ORDER BY cc.created_at, cc.id"
    );
    let replies: Vec<Row> = platform::sql::fetch_in(&mut *conn, &sql, &[], &ids).await?;
    let mut authors: Vec<&str> = tops.iter().filter(|r| !r.is_deleted()).map(|r| r.user_id.as_str()).collect();
    authors.extend(replies.iter().map(|r| r.user_id.as_str()));
    authors.sort_unstable();
    authors.dedup();
    let users = users::with_pictures(conn, media, &authors).await?;
    let mut by_parent: HashMap<String, Vec<Reply>> = HashMap::new();
    for r in replies {
        let parent = r.parent_id.clone().unwrap_or_default();
        by_parent.entry(parent).or_default().push(r.reply(&users, viewer));
    }
    Ok(tops
        .into_iter()
        .map(|r| {
            let replies = by_parent.remove(&r.id).unwrap_or_default();
            Shown {
                user: r.author(&users),
                message: shown_text(r.is_deleted(), &r.message).to_owned(),
                is_edited: is_edited(r.created_at, r.updated_at),
                is_deleted: r.is_deleted(),
                is_owner: viewer == Some(r.user_id.as_str()),
                reply_count: replies.len(),
                replies,
                created_at: drf_datetime(r.created_at),
                updated_at: drf_datetime(r.updated_at),
                id: r.id,
                comic_id: r.comic_id,
                chapter_id: r.chapter_id,
                parent_id: r.parent_id,
            }
        })
        .collect())
}

/// A comment about to change, locked: one of a live comic and, when it is
/// on a chapter, a live chapter (W4-MUC-9).
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub(crate) struct Target {
    pub id: String,
    pub comic_id: String,
    pub user_id: String,
    pub deleted: bool,
}

/// The comment `id` for a change, locked until the transaction ends;
/// `None` when missing or its comic or chapter is deleted.
pub(crate) async fn live_comment(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Target>> {
    sqlx::query_as(
        "SELECT cc.id, cc.comic_id, cc.user_id, cc.deleted_at IS NOT NULL AS deleted FROM comic_comment cc \
         JOIN comic c ON c.id = cc.comic_id AND c.deleted_at IS NULL \
         LEFT JOIN chapter ch ON ch.id = cc.chapter_id \
         WHERE cc.id = ? AND (cc.chapter_id IS NULL OR ch.deleted_at IS NULL) FOR UPDATE OF cc",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
}

/// Soft-deletes `target` as `actor` at `now` and takes one off its comic's
/// count, not below 0 (Django `_decrement_comment_count`).
pub(crate) async fn soft_delete(
    conn: &mut MySqlConnection,
    target: &Target,
    actor: &str,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE comic_comment SET deleted_at = ?, deleted_by = ?, updated_at = ?, updated_by = ? WHERE id = ?")
        .bind(now)
        .bind(actor)
        .bind(now)
        .bind(actor)
        .bind(&target.id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE comic SET comment_count = GREATEST(comment_count - 1, 0) WHERE id = ?")
        .bind(&target.comic_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// The comment routes.
pub(crate) fn routes() -> Router<ComicsState> {
    let c = format!("{PREFIX}/comments");
    Router::new()
        .route(&format!("{c}/comic/{{id}}/list/"), get(list::comic))
        .route(&format!("{c}/comic/{{id}}/create/"), post(write::on_comic))
        .route(&format!("{c}/chapter/{{id}}/list/"), get(list::chapter))
        .route(&format!("{c}/chapter/{{id}}/create/"), post(write::on_chapter))
        .route(&format!("{c}/{{id}}/"), patch(write::edit).delete(write::remove))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 3, 1).unwrap().and_hms_opt(10, 0, s).unwrap()
    }

    fn row(id: &str, user: &str, deleted: bool) -> Row {
        Row {
            id: id.into(),
            comic_id: "c".into(),
            chapter_id: None,
            parent_id: Some("p".into()),
            user_id: user.into(),
            message: "hello".into(),
            deleted_at: deleted.then(|| at(5)),
            created_at: at(0),
            updated_at: at(3),
        }
    }

    fn people() -> HashMap<String, WithPicture> {
        let u = WithPicture { id: "u1".into(), full_name: "A".into(), muid: "a@mulearn".into(), profile_pic: None };
        HashMap::from([("u1".to_owned(), u)])
    }

    #[test]
    fn a_reply_shows_its_author_and_owner() {
        let r = row("r1", "u1", false).reply(&people(), Some("u1"));
        assert_eq!(r.user.as_ref().map(|u| u.id.as_str()), Some("u1"));
        assert!(r.is_owner && r.is_edited && !r.is_deleted);
        assert_eq!(r.parent_id, "p");
        assert_eq!(r.message, "hello");
        assert!(!row("r1", "u1", false).reply(&people(), Some("u2")).is_owner);
        assert!(!row("r1", "u1", false).reply(&people(), None).is_owner);
    }

    #[test]
    fn a_deleted_comment_hides_text_and_author() {
        let r = row("r1", "u1", true);
        assert_eq!(r.author(&people()), None);
        let shown = r.reply(&people(), None);
        assert_eq!(shown.message, DELETED_TEXT);
        assert!(shown.is_deleted && shown.user.is_none());
    }
}
