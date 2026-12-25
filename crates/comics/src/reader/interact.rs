//! Likes and bookmarks (Django `LikeComicAPI`, `BookmarkComicAPI`,
//! `InteractionStatusAPI`).
//!
//! - Adding needs a published, live comic ("Validation failed." with
//!   `{"comic_id": [...]}` in `response`); a second add is 409.
//! - Removing deletes the caller's link, 404 when there is none.
//! - Each change moves the comic's counter in the same transaction, never
//!   below 0 (W4-MUC-12).

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::{MethodRouter, post};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::time::now_micros;
use serde_json::json;

use super::{COMIC_UNAVAILABLE, published_comic, validation_failed};
use crate::ComicsState;

/// A like or a bookmark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `comic_like_link`, `comic.like_count`.
    Like,
    /// `comic_bookmark_link`, `comic.bookmark_count`.
    Bookmark,
}

impl Kind {
    /// The link table.
    pub const fn table(self) -> &'static str {
        match self {
            Self::Like => "comic_like_link",
            Self::Bookmark => "comic_bookmark_link",
        }
    }

    /// The comic's counter column.
    pub const fn counter(self) -> &'static str {
        match self {
            Self::Like => "like_count",
            Self::Bookmark => "bookmark_count",
        }
    }

    /// `response.message` after an add.
    pub const fn added(self) -> &'static str {
        match self {
            Self::Like => "Comic liked successfully",
            Self::Bookmark => "Comic bookmarked successfully",
        }
    }

    /// The 409 text for a second add.
    pub const fn duplicate(self) -> &'static str {
        match self {
            Self::Like => "Comic already liked.",
            Self::Bookmark => "Comic already bookmarked.",
        }
    }

    /// `response.message` after a removal.
    pub const fn removed(self) -> &'static str {
        match self {
            Self::Like => "Comic unliked successfully",
            Self::Bookmark => "Comic bookmark removed successfully",
        }
    }

    /// The 404 text when there is nothing to remove.
    pub const fn missing(self) -> &'static str {
        match self {
            Self::Like => "Comic like not found.",
            Self::Bookmark => "Comic bookmark not found.",
        }
    }
}

/// `POST` and `DELETE` of one kind.
pub(crate) fn routes(kind: Kind) -> MethodRouter<ComicsState> {
    post(move |st: State<ComicsState>, user: AuthUser, id: Path<String>| add(st, user, id, kind))
        .delete(move |st: State<ComicsState>, user: AuthUser, id: Path<String>| remove(st, user, id, kind))
}

/// `POST reader/comics/{id}/likes/` or `…/bookmarks/`.
///
/// # Errors
/// 400 "Validation failed." for a comic that is not published and live;
/// 409 for a second add.
pub async fn add(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    kind: Kind,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let Some(comic) = published_comic(&mut tx, &id).await? else {
        return Err(validation_failed(json!({"comic_id": [COMIC_UNAVAILABLE]})));
    };
    let sql =
        format!("INSERT INTO {} (id, comic_id, user_id, created_by, created_at) VALUES (?, ?, ?, ?, ?)", kind.table());
    let inserted = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&comic)
        .bind(user.id())
        .bind(user.id())
        .bind(now_micros())
        .execute(&mut *tx)
        .await;
    match inserted {
        Err(sqlx::Error::Database(d)) if d.is_unique_violation() => {
            return Err(ApiError::Conflict(Box::new(Message::general(kind.duplicate()))));
        }
        other => other?,
    };
    let sql = format!("UPDATE comic SET {0} = {0} + 1 WHERE id = ?", kind.counter());
    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&comic).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok(&json!({"message": kind.added()})))
}

/// `DELETE reader/comics/{id}/likes/` or `…/bookmarks/`.
///
/// # Errors
/// 404 when the caller has no such link.
pub async fn remove(
    State(st): State<ComicsState>,
    user: AuthUser,
    Path(id): Path<String>,
    kind: Kind,
) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    let sql = format!("DELETE FROM {} WHERE comic_id = ? AND user_id = ?", kind.table());
    let gone = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&id).bind(user.id()).execute(&mut *tx).await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::NotFoundText(kind.missing().into()));
    }
    let sql = format!("UPDATE comic SET {0} = GREATEST({0} - 1, 0) WHERE id = ?", kind.counter());
    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok(&json!({"message": kind.removed()})))
}

/// `GET reader/comics/{id}/interaction-status/`: `{is_liked, is_bookmarked}`.
///
/// # Errors
/// Database errors.
pub async fn status(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let (liked, bookmarked): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM comic_like_link WHERE comic_id = ? AND user_id = ?), \
         EXISTS (SELECT 1 FROM comic_bookmark_link WHERE comic_id = ? AND user_id = ?)",
    )
    .bind(&id)
    .bind(user.id())
    .bind(&id)
    .bind(user.id())
    .fetch_one(&st.core.pool)
    .await?;
    Ok(envelope::ok(&json!({"is_liked": liked, "is_bookmarked": bookmarked})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_names_its_table_counter_and_texts() {
        assert_eq!((Kind::Like.table(), Kind::Like.counter()), ("comic_like_link", "like_count"));
        assert_eq!((Kind::Bookmark.table(), Kind::Bookmark.counter()), ("comic_bookmark_link", "bookmark_count"));
        assert_eq!(Kind::Like.added(), "Comic liked successfully");
        assert_eq!(Kind::Bookmark.added(), "Comic bookmarked successfully");
        assert_eq!(Kind::Like.duplicate(), "Comic already liked.");
        assert_eq!(Kind::Bookmark.duplicate(), "Comic already bookmarked.");
        assert_eq!(Kind::Like.removed(), "Comic unliked successfully");
        assert_eq!(Kind::Bookmark.removed(), "Comic bookmark removed successfully");
        assert_eq!(Kind::Like.missing(), "Comic like not found.");
        assert_eq!(Kind::Bookmark.missing(), "Comic bookmark not found.");
    }
}
