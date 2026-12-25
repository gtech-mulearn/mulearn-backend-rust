//! Comment moderation (`api/muComics/comment/admin_views.py`), for
//! `comic.moderate`: Comic Admin and Admins (owner default H-Q4, W4-MUC-5).
//!
//! | Route (`muComics/comments/admin/…`) | Methods |
//! |---|---|
//! | (root) | GET: every comment, newest first, as a flat list |
//! | `{id}/` | DELETE: removes any comment |
//!
//! - The list filters by `comic_id`, `chapter_id` and `user_id` (exact),
//!   hides deleted comments unless `include_deleted=true`, and shows only
//!   deleted ones with `deleted_only=true`; search looks at the text.
//! - Comments of a deleted comic or chapter are not listed or removed
//!   (W4-MUC-9).
//! - A removal is soft, takes one off the comic's count (not below 0) and
//!   writes a `COMIC_COMMENT_REMOVE` audit row in the same transaction.

use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use axum::routing::{delete, get};
use chrono::NaiveDateTime;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{SortMap, query_last};
use platform::permission::Permission;
use platform::sql::{Arg, Where};
use platform::time::{drf_datetime, now_micros};
use serde::Serialize;
use serde_json::{Value, json};

use crate::comments::list::search_text;
use crate::comments::write::COMMENT_NOT_FOUND;
use crate::comments::{is_edited, live_comment, soft_delete};
use crate::users::{self, WithPicture};
use crate::{ComicsState, PREFIX};

/// The joins the list's filter and rows need.
const FROM: &str =
    "FROM comic_comment cc JOIN comic c ON c.id = cc.comic_id LEFT JOIN chapter ch ON ch.id = cc.chapter_id";

/// A listed comment's row.
#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: String,
    comic_id: String,
    comic_title: String,
    chapter_id: Option<String>,
    chapter_title: Option<String>,
    parent_id: Option<String>,
    user_id: String,
    message: String,
    deleted_at: Option<NaiveDateTime>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
    deleted_by_id: Option<String>,
    deleted_by_name: Option<String>,
    deleted_by_muid: Option<String>,
    reply_count: i64,
}

/// A listed comment (Django `AdminCommentListSerializer`).
#[derive(Debug, Serialize)]
struct Shown {
    id: String,
    comic_id: String,
    comic_title: String,
    chapter_id: Option<String>,
    chapter_title: Option<String>,
    parent_id: Option<String>,
    user: Option<WithPicture>,
    message: String,
    is_edited: bool,
    is_deleted: bool,
    deleted_at: Option<String>,
    deleted_by_user: Option<Value>,
    reply_count: i64,
    created_at: String,
    updated_at: String,
}

/// Whether the query flag `key` is `true` in any case (Django
/// `.lower() == 'true'`).
///
/// ```
/// use comics::moderation::flag;
/// assert!(flag(Some("include_deleted=TRUE"), "include_deleted"));
/// assert!(!flag(Some("include_deleted=1"), "include_deleted"));
/// assert!(!flag(None, "deleted_only"));
/// ```
pub fn flag(raw: Option<&str>, key: &str) -> bool {
    query_last(raw, key).is_some_and(|v| v.to_lowercase() == "true")
}

/// The list's filter for the query `raw`.
///
/// ```
/// let w = comics::moderation::filter(Some("comic_id=c1&deleted_only=true"));
/// assert!(w.sql().contains("cc.comic_id = ?") && w.sql().contains("cc.deleted_at IS NOT NULL"));
/// ```
pub fn filter(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("c.deleted_at IS NULL AND (cc.chapter_id IS NULL OR ch.deleted_at IS NULL)", []);
    for (key, column) in [("comic_id", "cc.comic_id"), ("chapter_id", "cc.chapter_id"), ("user_id", "cc.user_id")] {
        if let Some(value) = query_last(raw, key).filter(|v| !v.is_empty()) {
            w.and(format!("{column} = ?"), [Arg::Str(value)]);
        }
    }
    if flag(raw, "deleted_only") {
        w.and("cc.deleted_at IS NOT NULL", []);
    } else if !flag(raw, "include_deleted") {
        w.and("cc.deleted_at IS NULL", []);
    }
    w.search(&["cc.message"], search_text(raw).as_deref());
    w
}

/// `GET comments/admin/`: the flat moderation list.
///
/// # Errors
/// 403 without `comic.moderate`.
pub async fn list(State(st): State<ComicsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ComicModerate).await?;
    let raw = raw.as_deref();
    let select = format!(
        "SELECT cc.id, cc.comic_id, c.title AS comic_title, cc.chapter_id, ch.title AS chapter_title, cc.parent_id, \
         cc.user_id, cc.message, cc.deleted_at, cc.created_at, cc.updated_at, du.id AS deleted_by_id, \
         du.full_name AS deleted_by_name, du.muid AS deleted_by_muid, (SELECT COUNT(*) FROM comic_comment r WHERE \
         r.parent_id = cc.id AND r.deleted_at IS NULL) AS reply_count {FROM} LEFT JOIN `user` du ON du.id = cc.deleted_by"
    );
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SortMap(&[]),
        tiebreak: "cc.id",
        default_order: "cc.created_at DESC, cc.id ASC",
    };
    let w = filter(raw);
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let mut authors: Vec<&str> = page.rows.iter().map(|r| r.user_id.as_str()).collect();
    authors.sort_unstable();
    authors.dedup();
    let mut conn = st.core.pool.acquire().await?;
    let users = users::with_pictures(&mut conn, &st.core.media, &authors).await?;
    let data: Vec<Shown> = page
        .rows
        .into_iter()
        .map(|r| {
            let deleted_by_user = r.deleted_by_id.map(|id| {
                json!({"id": id, "full_name": r.deleted_by_name.unwrap_or_default(), "muid": r.deleted_by_muid.unwrap_or_default()})
            });
            Shown {
                user: users.get(&r.user_id).cloned(),
                is_edited: is_edited(r.created_at, r.updated_at),
                is_deleted: r.deleted_at.is_some(),
                deleted_at: r.deleted_at.map(drf_datetime),
                deleted_by_user,
                created_at: drf_datetime(r.created_at),
                updated_at: drf_datetime(r.updated_at),
                id: r.id,
                comic_id: r.comic_id,
                comic_title: r.comic_title,
                chapter_id: r.chapter_id,
                chapter_title: r.chapter_title,
                parent_id: r.parent_id,
                message: r.message,
                reply_count: r.reply_count,
            }
        })
        .collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// `DELETE comments/admin/{id}/`: "Comment removed by moderator".
///
/// # Errors
/// 403 without `comic.moderate`; 404 "Comment not found"; 400 when it is
/// already deleted.
pub async fn remove(State(st): State<ComicsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::ComicModerate).await?;
    let mut tx = st.core.pool.begin().await?;
    let target = live_comment(&mut tx, &id).await?.ok_or_else(|| ApiError::NotFoundText(COMMENT_NOT_FOUND.into()))?;
    if target.deleted {
        return Err(ApiError::bad("Comment has already been deleted"));
    }
    soft_delete(&mut tx, &target, user.id(), now_micros()).await?;
    let entry = Entry {
        action: Action::ComicCommentRemove,
        actor_id: user.id(),
        subject_id: Some(&target.user_id),
        ig_id: None,
        entity_name: "comic_comment",
        entity_id: &target.id,
        old_data: None,
        new_data: None,
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Comment removed by moderator"))
}

/// The moderation routes.
pub(crate) fn routes() -> Router<ComicsState> {
    Router::new()
        .route(&format!("{PREFIX}/comments/admin/"), get(list))
        .route(&format!("{PREFIX}/comments/admin/{{id}}/"), delete(remove))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_defaults_to_live_comments_of_live_comics() {
        let w = filter(None);
        assert_eq!(
            w.sql(),
            "c.deleted_at IS NULL AND (cc.chapter_id IS NULL OR ch.deleted_at IS NULL) AND cc.deleted_at IS NULL"
        );
        assert_eq!(w.args(), &[] as &[Arg]);
    }

    #[test]
    fn filter_takes_exact_ids_and_the_deleted_flags() {
        let w = filter(Some("chapter_id=h&user_id=u&comic_id=&include_deleted=true&search=bad"));
        let sql = w.sql();
        assert!(sql.contains("cc.chapter_id = ?") && sql.contains("cc.user_id = ?") && !sql.contains("cc.comic_id"));
        assert!(!sql.contains("cc.deleted_at IS NULL") && sql.contains("cc.message LIKE ?"));
        assert_eq!(w.args()[..2], [Arg::Str("h".into()), Arg::Str("u".into())]);
        let only = filter(Some("deleted_only=true&include_deleted=false")).sql();
        assert!(only.ends_with("cc.deleted_at IS NOT NULL"));
    }
}
