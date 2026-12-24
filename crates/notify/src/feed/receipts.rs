//! The feed's writes: mark read, archive, delete; one item, a list, or all.
//!
//! An own row is updated in place. A broadcast is shared, so the caller's
//! state for it is their receipt ([`super::sync`]). Delete is the same soft
//! hide as archive: no learner removes a row. One id is looked up as the
//! caller's own row first, then as a broadcast they see; anything else is
//! 404 "Notification not found".
//!
//! Each write that changes something drops the caller's cached badge,
//! broadcasts included, now that the badge counts them ([`super::badge`]).

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::db::{NO_USER, lock_user};
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::Body;
use platform::sql::{Arg, IDS, query_in};
use platform::time::now_micros;
use serde_json::Value;
use sqlx::MySqlConnection;

use super::sync::{Mark, mark_all, mark_one};
use super::{badge, not_found};
use crate::NotifyState;
use crate::audience::{VISIBLE, visible_args};
use crate::ids::NotifId;

/// Most ids one bulk mark-read takes (W2-NTF-9; owner decision): the
/// feed's largest page.
pub const MAX_IDS: usize = 100;

/// `PATCH notification/{id}/read/`.
pub async fn read_one(State(st): State<NotifyState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    one(&st, &user, &id, Mark::Read).await?;
    Ok(ok_message("Notification marked as read"))
}

/// `PATCH notification/{id}/archive/`.
pub async fn archive(State(st): State<NotifyState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    one(&st, &user, &id, Mark::Archived).await?;
    Ok(ok_message("Notification archived"))
}

/// `DELETE notification/{id}/`: archives it.
pub async fn delete_one(State(st): State<NotifyState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    one(&st, &user, &id, Mark::Archived).await?;
    Ok(ok_message("Notification deleted"))
}

/// `PATCH notification/read-all/`: every unread own row (expired and
/// archived ones too, as Django does) and every broadcast the caller sees.
pub async fn read_all(State(st): State<NotifyState>, user: AuthUser) -> ApiResult<Response> {
    let n = many(&st, user.id(), Mark::Read, None).await?;
    Ok(ok_message(format!("{n} notification(s) marked as read")))
}

/// `DELETE notification/delete/all/`: archives every own row and every
/// broadcast the caller sees.
pub async fn delete_all(State(st): State<NotifyState>, user: AuthUser) -> ApiResult<Response> {
    let n = many(&st, user.id(), Mark::Archived, None).await?;
    Ok(ok_message(format!("{n} notification(s) deleted")))
}

/// `PATCH notification/read/` with `{"ids": [...]}`: ids that are not the
/// caller's, not visible, or not uuids are not counted.
pub async fn read_many(
    State(st): State<NotifyState>,
    user: AuthUser,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &body)?;
    let items = match body.get("ids") {
        Some(Value::Array(items)) if !items.is_empty() => items,
        _ => return Err(ApiError::bad("'ids' must be a non-empty list")),
    };
    if items.len() > MAX_IDS {
        return Err(ApiError::bad(format!("'ids' must have at most {MAX_IDS} items")));
    }
    let ids: BTreeSet<NotifId> = items.iter().filter_map(NotifId::parse).collect();
    let n = if ids.is_empty() { 0 } else { many(&st, user.id(), Mark::Read, Some(&ids)).await? };
    Ok(ok_message(format!("{n} notification(s) marked as read")))
}

/// The own-row update for `mark`: its `SET` and the state it changes.
fn own_update(mark: Mark) -> (&'static str, &'static str) {
    match mark {
        Mark::Read => ("is_read = 1, read_at = ?", "is_read = 0"),
        Mark::Archived => ("is_archived = 1", "is_archived = 0"),
    }
}

/// Marks own rows of the user (`ids`, or all of them); returns how many changed.
async fn mark_own(
    conn: &mut MySqlConnection,
    user_id: &str,
    mark: Mark,
    now: NaiveDateTime,
    ids: Option<&[&str]>,
) -> sqlx::Result<u64> {
    let (set, todo) = own_update(mark);
    let mut before = Vec::new();
    if mark == Mark::Read {
        before.push(Arg::Time(now));
    }
    before.push(Arg::Str(user_id.to_owned()));
    let sql = format!("UPDATE notification SET {set} WHERE user_id = ? AND {todo}");
    let done = match ids {
        Some(ids) => query_in(&format!("{sql} AND id IN ({IDS})"), &before, ids).execute(conn).await?,
        None => platform::bind_args!(sqlx::query(sqlx::AssertSqlSafe(sql)), before).execute(conn).await?,
    };
    Ok(done.rows_affected())
}

/// One id: the caller's own row, else a broadcast they see, else 404.
async fn one(st: &NotifyState, user: &AuthUser, raw_id: &str, mark: Mark) -> ApiResult<()> {
    let id = NotifId::from_path(raw_id).ok_or_else(not_found)?;
    let (now, user_id) = (now_micros(), user.id());
    let mut conn = st.core.pool.acquire().await?;
    let forms = [id.hex.as_str(), id.hyphenated.as_str()];
    if mark_own(&mut conn, user_id, mark, now, Some(&forms)).await? > 0 {
        badge::invalidate(&st.core.django_cache, &[user_id]).await;
        return Ok(());
    }
    let own: Option<i64> = sqlx::query_scalar("SELECT 1 FROM notification WHERE id IN (?, ?) AND user_id = ? LIMIT 1")
        .bind(&id.hex)
        .bind(&id.hyphenated)
        .bind(user_id)
        .fetch_optional(&mut *conn)
        .await?;
    if own.is_some() {
        return Ok(());
    }
    let sql = format!("SELECT b.id FROM broadcast_notification b WHERE b.id = ? AND {VISIBLE} LIMIT 1");
    let q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&id.hex);
    let broadcast: Option<String> =
        platform::bind_args!(q, visible_args(user_id, now)).fetch_optional(&mut *conn).await?;
    let broadcast = broadcast.ok_or_else(not_found)?;
    mark_one(&mut conn, user_id, &broadcast, mark, now).await?;
    badge::invalidate(&st.core.django_cache, &[user_id]).await;
    Ok(())
}

/// Own rows and receipts in one transaction, behind the user's row (ADR
/// 0017): two bulk marks at once queue instead of racing for the same new
/// receipts (W2-NTF-35). Returns how many changed.
async fn many(st: &NotifyState, user_id: &str, mark: Mark, ids: Option<&BTreeSet<NotifId>>) -> ApiResult<u64> {
    let now = now_micros();
    let own_ids: Option<Vec<&str>> =
        ids.map(|ids| ids.iter().flat_map(|id| [id.hex.as_str(), id.hyphenated.as_str()]).collect());
    let hex: Option<Vec<String>> = ids.map(|ids| ids.iter().map(|id| id.hex.clone()).collect());
    let mut tx = st.core.pool.begin().await?;
    if !lock_user(&mut tx, user_id).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    let own = mark_own(&mut tx, user_id, mark, now, own_ids.as_deref()).await?;
    let shared = mark_all(&mut tx, user_id, mark, now, hex.as_deref()).await?;
    tx.commit().await?;
    let n = own + shared;
    if n > 0 {
        badge::invalidate(&st.core.django_cache, &[user_id]).await;
    }
    Ok(n)
}
