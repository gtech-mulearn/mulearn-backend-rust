//! The learner writes of `learner_views.py`: try a statement, submit or
//! withdraw a solution link, leave. The user always comes from the token.
//! Each write locks the statement first and checks its status and deadline
//! there, as Django does (one lock order: statement, then interaction).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::time::now_micros;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::form;
use super::learner::{mine, payload, published};
use super::rows::counts_for;
use super::{conflict, deadline_passed, lock, lock_published, not_found};
use crate::ProjectsState;

/// `_locked()`.
pub const LOCKED: &str = "The deadline has passed; your submission can no longer be changed.";

/// The 409 of a write after the deadline (`what`: interactions or submissions).
fn closed(what: &str) -> ApiError {
    conflict(&format!("This problem statement is no longer accepting {what}."))
}

/// `_published_or_none` and the deadline, before the body is read.
async fn open(conn: &mut MySqlConnection, id: &str, what: &str) -> ApiResult<String> {
    let row = published(conn, id).await?;
    if deadline_passed(row.deadline, chrono::Utc::now().naive_utc()) {
        return Err(closed(what));
    }
    Ok(row.id)
}

/// `_lock_open_statement`: the same checks again on the locked row.
async fn lock_open(conn: &mut MySqlConnection, id: &str, what: &str) -> ApiResult<()> {
    let held = lock_published(conn, id).await?.ok_or_else(not_found)?;
    if deadline_passed(held.deadline, now_micros()) {
        return Err(closed(what));
    }
    Ok(())
}

/// A foreign key failure on an interaction write: the statement or the
/// caller's account went away (`_write_conflict`).
fn write_failed(e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.is_foreign_key_violation() => ApiError::NotFoundText("User not found.".into()),
        _ => e.into(),
    }
}

/// `PUT …/{id}/interaction/`: Trying, unless already Submitted;
/// "Interaction saved." with `{status, counts}`.
pub async fn start(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let id = open(&mut conn, &id, "interactions").await?;
    form::interaction(&Body::parse(&headers, &bytes)?)?;
    let mut tx = st.core.pool.begin().await?;
    lock_open(&mut tx, &id, "interactions").await?;
    let status = if let Some(m) = mine(&mut tx, &id, user.id()).await? {
        m.status
    } else {
        let now = now_micros();
        sqlx::query(
            "INSERT INTO problem_statement_interaction (id, problem_statement_id, user_id, status, created_at, updated_at)
             VALUES (?, ?, ?, 'Trying', ?, ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&id)
        .bind(user.id())
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(write_failed)?;
        "Trying".to_owned()
    };
    tx.commit().await?;
    let counts = counts_for(&mut conn, &id).await?;
    Ok(envelope::ok_with(&Message::general("Interaction saved."), &json!({"status": status, "counts": counts})))
}

/// `_submission_locked`: the caller's submission is past its deadline.
/// Locks the statement (any status) in `tx`.
async fn submission_locked(tx: &mut MySqlConnection, id: &str, user: &str) -> ApiResult<bool> {
    let Some(held) = lock(tx, id, None).await? else { return Ok(false) };
    if !deadline_passed(held.deadline, now_micros()) {
        return Ok(false);
    }
    Ok(mine(tx, id, user).await?.is_some_and(|m| m.status == "Submitted"))
}

/// `DELETE …/{id}/interaction/`: any status, the statement published or
/// not, but not a submission past its deadline.
pub async fn leave(State(st): State<ProjectsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    if submission_locked(&mut tx, &id, user.id()).await? {
        return Err(conflict(LOCKED));
    }
    let gone = sqlx::query("DELETE FROM problem_statement_interaction WHERE problem_statement_id = ? AND user_id = ?")
        .bind(&id)
        .bind(user.id())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::NotFoundText("You have no interaction with this problem statement.".into()));
    }
    Ok(envelope::ok_message("Interaction removed."))
}

/// `PUT …/{id}/submission/`: Submitted with the link; "Submission saved."
/// with the interaction and the counts.
pub async fn submit(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let mut conn = st.core.pool.acquire().await?;
    let id = open(&mut conn, &id, "submissions").await?;
    let url = form::submission(&Body::parse(&headers, &bytes)?)?;
    let mut tx = st.core.pool.begin().await?;
    lock_open(&mut tx, &id, "submissions").await?;
    let now = now_micros();
    if mine(&mut tx, &id, user.id()).await?.is_some() {
        sqlx::query(
            "UPDATE problem_statement_interaction SET status = 'Submitted', submission_url = ?, submitted_at = ?,
                    updated_at = ? WHERE problem_statement_id = ? AND user_id = ?",
        )
        .bind(&url)
        .bind(now)
        .bind(now)
        .bind(&id)
        .bind(user.id())
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO problem_statement_interaction
                    (id, problem_statement_id, user_id, status, submission_url, submitted_at, created_at, updated_at)
             VALUES (?, ?, ?, 'Submitted', ?, ?, ?, ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&id)
        .bind(user.id())
        .bind(&url)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(write_failed)?;
    }
    let saved = mine(&mut tx, &id, user.id()).await?;
    tx.commit().await?;
    let mut out = payload(saved.as_ref());
    if let Value::Object(map) = &mut out {
        map.insert("counts".into(), counts_for(&mut conn, &id).await?);
    }
    Ok(envelope::ok_with(&Message::general("Submission saved."), &out))
}

/// `DELETE …/{id}/submission/`: back to Trying with the link cleared, not
/// after the deadline.
pub async fn withdraw(State(st): State<ProjectsState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let mut tx = st.core.pool.begin().await?;
    if submission_locked(&mut tx, &id, user.id()).await? {
        return Err(conflict(LOCKED));
    }
    let changed = sqlx::query(
        "UPDATE problem_statement_interaction SET status = 'Trying', submission_url = NULL, submitted_at = NULL,
                updated_at = ? WHERE problem_statement_id = ? AND user_id = ? AND status = 'Submitted'",
    )
    .bind(now_micros())
    .bind(&id)
    .bind(user.id())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if changed.rows_affected() == 0 {
        return Err(ApiError::NotFoundText("You have no submission for this problem statement.".into()));
    }
    Ok(envelope::ok_message("Submission withdrawn."))
}
