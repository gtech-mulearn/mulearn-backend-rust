//! Votes (`ProjectVoteAPI`): one per person and project, changed by voting
//! again.
//!
//! - An unknown, missing or hidden project is 400 "project not found"
//!   (W4-PRJ-2: Django answered 500).
//! - The owner cannot vote on their own project, and only published
//!   projects take votes (W4-PRJ-6, W4-PRJ-11).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::Body;
use platform::time::now_micros;
use serde_json::{Value, json};

use super::render::{NoteRow, VOTES};
use super::{Head, NOT_FOUND, uuid_path, visible};
use crate::ProjectsState;

/// The refusal of a vote on one's own project.
pub const OWN_PROJECT: &str = "you cannot vote on your own project";

/// The refusal of a vote or comment on a draft or archived project.
pub const NOT_PUBLISHED: &str = "only published projects take votes and comments";

/// `vote`: `upvote` or `downvote`, exactly.
fn vote_value(body: &Body) -> Option<&str> {
    body.get("vote").and_then(Value::as_str).filter(|v| matches!(*v, "upvote" | "downvote"))
}

/// Why `user` may not vote on `head`, if they may not.
///
/// ```
/// use projects::projects::{Head, vote_refusal};
/// let head = |status: &str| Head { id: "p".into(), title: "t".into(), status: status.into(), logo: None, created_by: "o".into() };
/// assert_eq!(vote_refusal(&head("published"), "me"), None);
/// assert_eq!(vote_refusal(&head("published"), "o"), Some("you cannot vote on your own project"));
/// assert_eq!(vote_refusal(&head("draft"), "me"), Some("only published projects take votes and comments"));
/// ```
pub fn vote_refusal(head: &Head, user: &str) -> Option<&'static str> {
    if head.owned_by(user) {
        Some(OWN_PROJECT)
    } else if !head.is_published() {
        Some(NOT_PUBLISHED)
    } else {
        None
    }
}

/// `POST dashboard/projects/vote/`: `{Vote: {...}}`.
pub async fn cast(
    State(st): State<ProjectsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let vote = vote_value(&body).ok_or_else(|| ApiError::bad("invalid vote value"))?;
    let project = body.get("project").and_then(Value::as_str).unwrap_or_default();
    let mut tx = st.core.pool.begin().await?;
    let head = visible(&mut tx, project, user.id()).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if let Some(refusal) = vote_refusal(&head, user.id()) {
        return Err(ApiError::bad(refusal));
    }
    let now = now_micros();
    let written = sqlx::query(
        "INSERT INTO projects_votes (id, vote, project_id, user_id, created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE vote = VALUES(vote), created_by = VALUES(created_by),
                                 updated_by = VALUES(updated_by), updated_at = VALUES(updated_at)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(vote)
    .bind(&head.id)
    .bind(user.id())
    .bind(user.id())
    .bind(user.id())
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await;
    match written {
        Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => return Err(ApiError::bad(NOT_FOUND)),
        other => other?,
    };
    let sql = format!("{VOTES} WHERE v.project_id = ? AND v.user_id = ?");
    let row: NoteRow =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(&head.id).bind(user.id()).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok(&json!({"Vote": row.vote()})))
}

/// `DELETE dashboard/projects/vote/{id}/`: the caller's own vote.
pub async fn remove(State(st): State<ProjectsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let id = uuid_path(&id)?;
    let gone = sqlx::query("DELETE FROM projects_votes WHERE id = ? AND user_id = ?")
        .bind(id)
        .bind(user.id())
        .execute(&st.core.pool)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::bad("vote not found"));
    }
    Ok(envelope::ok_message("Vote deleted successfully"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_vote_values_pass() {
        let body = |v: Value| Body::from_json(json!({"vote": v}).as_object().unwrap().clone());
        assert_eq!(vote_value(&body(json!("upvote"))), Some("upvote"));
        assert_eq!(vote_value(&body(json!("downvote"))), Some("downvote"));
        assert_eq!(vote_value(&body(json!("Upvote"))), None);
        assert_eq!(vote_value(&body(json!(1))), None);
        assert_eq!(vote_value(&Body::default()), None);
    }
}
