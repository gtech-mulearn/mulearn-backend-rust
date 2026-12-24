//! `POST`, `PATCH` and `DELETE campuses/<campus_id>/notes/`: Django's `EnablerCampusNoteAPI.post`, `.patch`
//! and `.delete`.
//!
//! Each write is one transaction that starts by locking the caller's row ([`platform::db::lock_user`],
//! ADR 0017; 400 [`NO_USER`] for an account suspended or erased meanwhile), so the caller's organisation
//! links, which every link write changes under that same lock, cannot change before the commit.
//!
//! - `POST` needs the campus to be one of the caller's ([`super::super::campuses::one`]; 400 [`NOT_ASSIGNED`]),
//!   then checks the body ([`form`]) and answers the new note (Django answered `{}`: W3-ENH-8).
//! - `PATCH` needs the campus too (an edit is not one of the things E-Q2 keeps open after a campus goes),
//!   then [`form::NOTE_ID`], then the caller's own note on that campus, locked (400 [`NOT_FOUND`]), then the
//!   other keys; it writes only the fields sent, with the editor and the time, and answers the note
//!   (Django refused every edit: W3-ENH-1, W3-ENH-8).
//! - `DELETE` removes the caller's own note on that campus by [`form::NOTE_ID`], even when the campus is no
//!   longer theirs (owner default E-Q2), and answers `{}`.
//!
//! A body that is not a JSON object is DRF's 400 (Django's PATCH and DELETE failed with a 500 on it).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::db::NO_USER;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::{Body, Errors};
use platform::sql::Arg;
use sqlx::{MySql, Transaction};

use super::form::{self, CREATE_KEYS, DEFAULT_PRIORITY, DEFAULT_STATUS, NO_NOTE_ID, UPDATE_KEYS};
use super::{Note, read};
use crate::CampusState;
use crate::enabler::{NOT_ASSIGNED, campuses, gate};

/// Django's answer to a POST.
pub const ADDED: &str = "Note added successfully";
/// Django's answer to a PATCH.
pub const UPDATED: &str = "Note updated successfully";
/// Django's answer to a DELETE.
pub const DELETED: &str = "Note deleted successfully";
/// Django's 400 for a note that is not the caller's on this campus.
pub const NOT_FOUND: &str = "Note not found";

/// The write's transaction, the caller's row locked: 403 without the role, 400 [`NO_USER`] for an account
/// suspended or erased meanwhile.
async fn begin(st: &CampusState, user: &AuthUser) -> ApiResult<Transaction<'static, MySql>> {
    gate(st, user).await?;
    let mut tx = st.core.pool.begin().await?;
    if !platform::db::lock_user(&mut tx, user.id()).await?.is_active() {
        return Err(ApiError::bad(NO_USER));
    }
    Ok(tx)
}

/// 400 [`NOT_ASSIGNED`] unless `campus_id` is one of the caller's campuses.
async fn assigned(tx: &mut Transaction<'static, MySql>, user: &AuthUser, campus_id: &str) -> ApiResult<()> {
    match campuses::one(&mut **tx, user.id(), campus_id).await? {
        Some(_) => Ok(()),
        None => Err(ApiError::bad(NOT_ASSIGNED)),
    }
}

/// The request body as an object; DRF's 400 (`response`) otherwise.
fn object(headers: &HeaderMap, bytes: &[u8]) -> ApiResult<Body> {
    let body = Body::parse(headers, bytes)?;
    match body.shape_error() {
        Some(e) => Err(e),
        None => Ok(body),
    }
}

/// The note `id` as written, before the commit (it is new or locked, so it is there).
async fn written(tx: &mut Transaction<'static, MySql>, id: &str) -> ApiResult<Note> {
    Ok(read(&mut **tx, id).await?.ok_or(sqlx::Error::RowNotFound)?)
}

/// `POST campuses/<campus_id>/notes/`.
///
/// # Errors
/// The refusals above, the body's field errors (`response`), or a failed query.
pub async fn add(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(campus_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let mut tx = begin(&st, &user).await?;
    assigned(&mut tx, &user, &campus_id).await?;
    let body = object(&headers, &bytes)?;
    let draft = form::draft(&body, &CREATE_KEYS, true, today()).map_err(Errors::into_response_error)?;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO enabler_campus_note (id, enabler_id, campus_id, note, status, priority, follow_up_date,
                                          created_by, updated_by, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(user.id())
    .bind(&campus_id)
    .bind(draft.note.unwrap_or_default())
    .bind(draft.status.unwrap_or(DEFAULT_STATUS))
    .bind(draft.priority.unwrap_or(DEFAULT_PRIORITY))
    .bind(draft.follow_up_date.flatten())
    .bind(user.id())
    .bind(user.id())
    .execute(&mut *tx)
    .await?;
    let note = written(&mut tx, &id).await?;
    tx.commit().await?;
    Ok(envelope::ok_with(&Message::general(ADDED), &note.json()))
}

/// `PATCH campuses/<campus_id>/notes/`.
///
/// # Errors
/// The refusals above, the body's field errors (`response`), or a failed query.
pub async fn edit(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(campus_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let mut tx = begin(&st, &user).await?;
    assigned(&mut tx, &user, &campus_id).await?;
    let mut body = object(&headers, &bytes)?;
    let note_id = form::note_id(&mut body).ok_or_else(|| ApiError::bad(NO_NOTE_ID))?;
    let own: Option<String> = sqlx::query_scalar(
        "SELECT id FROM enabler_campus_note WHERE id = ? AND campus_id = ? AND enabler_id = ? FOR UPDATE",
    )
    .bind(&note_id)
    .bind(&campus_id)
    .bind(user.id())
    .fetch_optional(&mut *tx)
    .await?;
    if own.is_none() {
        return Err(ApiError::bad(NOT_FOUND));
    }
    let draft = form::draft(&body, &UPDATE_KEYS, false, today()).map_err(Errors::into_response_error)?;
    let (sets, mut args) = draft.sets(user.id());
    args.push(Arg::Str(note_id.clone()));
    let sql = format!("UPDATE enabler_campus_note SET {sets} WHERE id = ?");
    platform::bind_args!(sqlx::query(sqlx::AssertSqlSafe(sql)), args).execute(&mut *tx).await?;
    let note = written(&mut tx, &note_id).await?;
    tx.commit().await?;
    Ok(envelope::ok_with(&Message::general(UPDATED), &note.json()))
}

/// `DELETE campuses/<campus_id>/notes/`.
///
/// # Errors
/// The refusals above, or a failed query.
pub async fn remove(
    State(st): State<CampusState>,
    user: AuthUser,
    Path(campus_id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let mut tx = begin(&st, &user).await?;
    let mut body = object(&headers, &bytes)?;
    let note_id = form::note_id(&mut body).ok_or_else(|| ApiError::bad(NO_NOTE_ID))?;
    let gone = sqlx::query("DELETE FROM enabler_campus_note WHERE id = ? AND campus_id = ? AND enabler_id = ?")
        .bind(&note_id)
        .bind(&campus_id)
        .bind(user.id())
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if gone == 0 {
        return Err(ApiError::bad(NOT_FOUND));
    }
    tx.commit().await?;
    Ok(envelope::ok_message(DELETED))
}

/// Today's UTC date, the earliest follow-up day (Django's `timezone.now().date()` with `TIME_ZONE = "UTC"`).
fn today() -> chrono::NaiveDate {
    chrono::Utc::now().date_naive()
}
