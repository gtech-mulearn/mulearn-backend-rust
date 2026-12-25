//! Taking a seat (Django `SessionJoinAPI` and `MentorAddParticipantAPI`,
//! participant_views.py:13-60, `ParticipantJoinSerializer` and
//! `MentorAddParticipantSerializer`, serializers.py:1621-1704).
//!
//! Both lock the session row, then check in Django's order under the lock,
//! so the cap and the one-row-per-user rule hold under concurrent joins. A
//! join and an add follow the audience rule of the available list, and
//! only before the session ends (W4-MEN-15); a deleted session is not found.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors};
use platform::time::now_micros;
use sqlx::MySqlConnection;

use super::by_id;
use crate::sessions::audience::Viewer;
use crate::sessions::store::{self, Locked};
use crate::sessions::{NOT_FOUND, SCHEDULED};
use crate::{MentorsState, access};

/// The refusal of a session that has ended.
pub const ENDED: &str = "This session has already ended.";

/// The checks after the status, for `user_id` taking a seat on session
/// `id`; the refusal texts are the caller's (`not_eligible`, `seated`).
async fn seat_checks(
    conn: &mut MySqlConnection,
    id: &str,
    s: &Locked,
    user_id: &str,
    texts: (&str, &str),
) -> ApiResult<()> {
    if s.ends_at <= now_micros() {
        return Err(ApiError::bad(ENDED));
    }
    let viewer = Viewer::of(conn, user_id).await?;
    if !viewer.admits(conn, id).await? {
        return Err(ApiError::bad(texts.0));
    }
    if store::full(conn, id, s.max_participants).await? {
        return Err(ApiError::bad("Session has reached its maximum participant limit."));
    }
    if store::seated(conn, id, user_id).await? {
        return Err(ApiError::bad(texts.1));
    }
    Ok(())
}

/// Adds `user_id` as an INVITED MENTEE and answers the new row.
async fn seat(mut tx: sqlx::Transaction<'_, sqlx::MySql>, id: &str, user_id: &str, text: &str) -> ApiResult<Response> {
    let ids = store::add_links(&mut tx, &[id], user_id, "MENTEE", now_micros()).await?;
    let row = by_id(&mut tx, &ids[0]).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("lost seat")))?;
    tx.commit().await?;
    Ok(ok_with(&Message::general(text), &row.json()))
}

/// POST `session/participation/join/{id}/`.
///
/// # Errors
/// A body key (the serializer has no fields), Django's refusals (400), the
/// end and audience refusals, or a failed write.
pub async fn join(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    crate::form::strict(&Body::parse(&headers, &bytes)?, &[])?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let s = store::lock(&mut tx, &id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if !s.status.eq_ignore_ascii_case(SCHEDULED) {
        return Err(ApiError::bad("Only scheduled sessions can be joined."));
    }
    seat_checks(
        &mut tx,
        &id,
        &s,
        me,
        ("You are not eligible to join this session.", "You have already joined this session."),
    )
    .await?;
    seat(tx, &id, me, "Successfully joined the session.").await
}

/// POST `session/participant/add/{id}/`: the creator seats a user by μID.
///
/// # Errors
/// The gates, DRF's field errors, Django's refusals, the end and audience
/// refusals, or a failed write.
pub async fn add(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    crate::form::strict(&body, &["muid"])?;
    let muid = match body.char("muid", &CharSpec::text(100), true).and_then(|m| {
        let m = m.unwrap_or_default();
        crate::form::safe_text(&m).map(|()| m)
    }) {
        Ok(m) => m,
        Err(text) => {
            let mut e = Errors::default();
            e.add("muid", text);
            return Err(e.into_message_error());
        }
    };
    let mut conn = st.core.pool.acquire().await?;
    let found: Option<String> = sqlx::query_scalar(concat!(
        "SELECT u.id FROM `user` u WHERE u.muid = ? AND ",
        platform::active_user!(),
        " LIMIT 1"
    ))
    .bind(&muid)
    .fetch_optional(&mut *conn)
    .await?;
    drop(conn);
    let Some(learner) = found else {
        return Err(ApiError::bad("User with this muid not found or is suspended."));
    };
    let mut tx = st.core.pool.begin().await?;
    let s = store::lock(&mut tx, &id).await?.ok_or_else(|| ApiError::bad(NOT_FOUND))?;
    if s.created_by != user.id() {
        return Err(ApiError::bad("You do not have permission to add participants to this session."));
    }
    if !s.status.eq_ignore_ascii_case(SCHEDULED) {
        return Err(ApiError::bad("Only scheduled sessions can accept participants."));
    }
    seat_checks(
        &mut tx,
        &id,
        &s,
        &learner,
        ("This user is not eligible to join this session.", "This user is already a participant of this session."),
    )
    .await?;
    seat(tx, &id, &learner, "Successfully added participant to the session.").await
}
