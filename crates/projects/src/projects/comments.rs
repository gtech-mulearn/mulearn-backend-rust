//! Comments (`ProjectCommentAPI`, `CommentSerializer`).
//!
//! - At most [`MAX_COMMENT`] characters; an edit cannot move a comment to
//!   another project (`project` is read-only on PUT); the project's owner
//!   and Admins may delete any comment on it (W4-PRJ-5).
//! - Only published projects the caller may see take comments
//!   (W4-PRJ-11); a hidden project is DRF's "Invalid pk".

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, CharSpec, Errors, char_field, no_such_pk, pk_text};
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::render::{COMMENTS, NoteRow};
use super::votes::NOT_PUBLISHED;
use super::{is_moderator, uuid_path, visible};
use crate::ProjectsState;

/// Longest comment, in characters.
pub const MAX_COMMENT: usize = 2000;

/// Django's answer to a comment that is not the caller's to change.
pub const NOT_OWNED: &str = "comment not found or not owned";

const COMMENT: CharSpec = CharSpec { max_length: Some(MAX_COMMENT), allow_null: false, allow_blank: false, trim: true };

/// The serializer's fields, read-only ones included (an edit may echo them).
const KEYS: [&str; 7] = ["id", "comment", "project", "user", "user_id", "created_at", "updated_at"];

/// One comment as the routes answer it.
async fn reread(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Value> {
    let sql = format!("{COMMENTS} WHERE c.id = ?");
    let row: NoteRow = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(conn).await?;
    Ok(json!({"Comment": row.comment()}))
}

/// `POST dashboard/projects/comment/`: `{Comment: {...}}`.
pub async fn create(
    State(st): State<ProjectsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut errors = Errors::default();
    let comment = char_field(body.get("comment").unwrap_or(&Value::Null), &COMMENT)
        .map_err(|m| errors.add("comment", m))
        .ok()
        .flatten();
    let mut tx = st.core.pool.begin().await?;
    let mut head = None;
    match pk_text(body.get("project").unwrap_or(&Value::Null), false) {
        Ok(Some(pk)) => match visible(&mut tx, &pk, user.id()).await? {
            Some(found) => head = Some(found),
            None => errors.add("project", no_such_pk(&pk)),
        },
        Ok(None) => {}
        Err(m) => errors.add("project", m),
    }
    let (Some(comment), Some(head), true) = (comment, head, errors.is_empty()) else {
        return Err(errors.into_general_error());
    };
    if !head.is_published() {
        return Err(ApiError::bad(NOT_PUBLISHED));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO projects_comments (id, comment, project_id, user_id, created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&comment)
    .bind(&head.id)
    .bind(user.id())
    .bind(user.id())
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let out = reread(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(envelope::ok(&out))
}

/// `PUT dashboard/projects/comment/{id}/`: the caller's own comment, its
/// text only; `{Comment: {...}}`.
pub async fn edit(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let id = uuid_path(&id)?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let project: Option<String> =
        sqlx::query_scalar("SELECT project_id FROM projects_comments WHERE id = ? AND user_id = ? FOR UPDATE")
            .bind(id)
            .bind(user.id())
            .fetch_optional(&mut *tx)
            .await?;
    let project = project.ok_or_else(|| ApiError::bad(NOT_OWNED))?;
    if let Some(e) = body.shape_errors().or_else(|| body.unknown_fields(&KEYS)) {
        return Err(e.into_general_error());
    }
    let comment = match body.get("comment") {
        Some(v) => Some(char_field(v, &COMMENT).map_err(|m| {
            let mut e = Errors::default();
            e.add("comment", m);
            e.into_general_error()
        })?),
        None => None,
    };
    let open = visible(&mut tx, &project, user.id()).await?.is_some_and(|h| h.is_published());
    if !open {
        return Err(ApiError::bad(NOT_PUBLISHED));
    }
    let sql =
        "UPDATE projects_comments SET comment = COALESCE(?, comment), updated_by = ?, updated_at = ? WHERE id = ?";
    sqlx::query(sql).bind(comment.flatten()).bind(user.id()).bind(now_micros()).bind(id).execute(&mut *tx).await?;
    let out = reread(&mut tx, id).await?;
    tx.commit().await?;
    Ok(envelope::ok(&out))
}

/// `DELETE dashboard/projects/comment/{id}/`: by its author, the project's
/// owner or an Admin.
pub async fn remove(State(st): State<ProjectsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let id = uuid_path(&id)?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, String)> = sqlx::query_as(
        "SELECT c.user_id, p.created_by FROM projects_comments c JOIN projects p ON p.id = c.project_id
          WHERE c.id = ? FOR UPDATE OF c",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let allowed = match &found {
        Some((author, owner)) if author == user.id() || owner == user.id() => true,
        Some(_) => is_moderator(&st, &user).await?,
        None => false,
    };
    if !allowed {
        return Err(ApiError::bad(NOT_OWNED));
    }
    sqlx::query("DELETE FROM projects_comments WHERE id = ?").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("comment deleted successfully"))
}
