//! A participant's record (Django `MentorParticipantUpdateAPI` and
//! `ParticipantFeedbackAPI`, participant_views.py:130-203,
//! `ParticipantUpdateSerializer` and `ParticipantFeedbackSerializer`,
//! serializers.py:1783-1830).
//!
//! The session's creator records attendance, a note and minutes; a mentee
//! who attended leaves feedback and a rating. Only MENTEE rows take feedback
//! (W4-MEN-17), and a null feedback is "empty" rather than a 500.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::form::{Body, Errors, integer_field};
use platform::py;
use platform::sql::{Arg, execute};
use serde_json::{Value, json};

use super::by_id;
use crate::form::{choice, long_text, text};
use crate::sessions::form::{INT_MAX, general, keep, present};
use crate::{MentorsState, access};

/// `AttendanceStatus`'s values.
pub const ATTENDANCE: [&str; 3] = ["INVITED", "ATTENDED", "ABSENT"];

/// A nullable integer field in `min..=max`, marking whether it was sent.
#[expect(clippy::option_option, reason = "absent, null or a value")]
fn sent_int(body: &Body, key: &str, min: i64, max: i64) -> Result<Option<Option<i64>>, String> {
    match body.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => integer_field(v, Some(min), Some(max)).map(|n| Some(Some(n))),
    }
}

/// The columns a write sets, in the serializer's order.
type Set = Vec<(&'static str, Arg)>;

/// Sets `set` on participant row `id`.
async fn write(conn: &mut sqlx::MySqlConnection, id: &str, set: Set) -> sqlx::Result<()> {
    if set.is_empty() {
        return Ok(());
    }
    let columns: Vec<String> = set.iter().map(|(c, _)| format!("{c} = ?")).collect();
    let sql = format!("UPDATE mentorship_session_user_link SET {} WHERE id = ?", columns.join(", "));
    let mut args: Vec<Arg> = set.into_iter().map(|(_, v)| v).collect();
    args.push(Arg::Str(id.to_owned()));
    execute(conn, sql, args).await.map(|_| ())
}

/// PATCH `session/participant/update/{link_id}/`.
///
/// # Errors
/// The gates, Django's coded 404 and 403, DRF's errors, or a failed write.
pub async fn update(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, String)> = sqlx::query_as(
        "SELECT l.id, s.created_by FROM mentorship_session_user_link l JOIN mentorship_session s ON s.id = l.session_id \
         WHERE l.id = ? FOR UPDATE",
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?;
    let (link, creator) = found.ok_or_else(|| ApiError::coded(404, "Participant record not found."))?;
    if creator != user.id() {
        return Err(ApiError::coded(403, "You don't have permission to update participants for this session."));
    }
    crate::form::strict(&body, &["attendance_status", "progress_note", "contributed_minutes"])?;
    let mut e = Errors::default();
    let status = keep(&mut e, "attendance_status", present(&body, "attendance_status", |v| choice(v, &ATTENDANCE)));
    let sent_note = body.get("progress_note").is_some();
    let note = keep(&mut e, "progress_note", text(&body, "progress_note", 500, true));
    let minutes = keep(&mut e, "contributed_minutes", sent_int(&body, "contributed_minutes", -INT_MAX - 1, INT_MAX));
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    let minutes = minutes.flatten();
    if minutes.flatten().is_some_and(|m| m <= 0) {
        return Err(general("Contributed minutes must be greater than zero."));
    }
    let mut set: Set = Vec::new();
    if let Some(s) = status.flatten() {
        set.push(("attendance_status", Arg::Str(s.into())));
    }
    if sent_note {
        set.push(("progress_note", Arg::MaybeStr(note.flatten())));
    }
    if let Some(m) = minutes {
        set.push(("contributed_minutes", Arg::MaybeStr(m.map(|m| m.to_string()))));
    }
    write(&mut tx, &link, set).await?;
    let row = by_id(&mut tx, &link).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("lost {link}")))?;
    tx.commit().await?;
    Ok(ok_with(
        &Message::general("Participant record updated successfully."),
        &json!({
            "attendance_status": row.attendance_status,
            "progress_note": row.progress_note,
            "contributed_minutes": row.contributed_minutes,
        }),
    ))
}

/// The feedback rules after the field checks (`validate`), on the row's
/// attendance; `Ok` or the refusal.
///
/// ```
/// use serde_json::json;
/// use mentors::participants::record::feedback_rules;
/// assert!(feedback_rules(Some(Some("Good")), Some(Some(5)), "ATTENDED").is_ok());
/// assert!(feedback_rules(None, None, "ATTENDED").is_err());
/// assert!(feedback_rules(Some(None), None, "ATTENDED").is_err());
/// assert!(feedback_rules(None, Some(Some(6)), "ATTENDED").is_err());
/// assert!(feedback_rules(None, Some(None), "ATTENDED").is_ok());
/// assert!(feedback_rules(None, Some(Some(3)), "INVITED").is_err());
/// ```
///
/// # Errors
/// Django's refusal.
pub fn feedback_rules(feedback: Option<Option<&str>>, rating: Option<Option<i64>>, attendance: &str) -> ApiResult<()> {
    if feedback.is_none() && rating.is_none() {
        return Err(general("At least one of 'feedback' or 'rating' must be provided."));
    }
    if feedback.is_some_and(|f| f.is_none_or(|f| py::strip(f).is_empty())) {
        return Err(crate::sessions::form::field("feedback", "Feedback cannot be empty."));
    }
    if rating.flatten().is_some_and(|r| !(1..=5).contains(&r)) {
        return Err(crate::sessions::form::field("rating", "Rating must be between 1 and 5."));
    }
    if !attendance.eq_ignore_ascii_case("ATTENDED") {
        return Err(general("You can only leave feedback for sessions you have attended."));
    }
    Ok(())
}

/// PATCH `session/participant/feedback/{session_id}/`.
///
/// # Errors
/// Django's coded 404, DRF's errors, the rules, or a failed write.
pub async fn feedback(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(session): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let found: Option<(String, String)> = sqlx::query_as(
        "SELECT id, attendance_status FROM mentorship_session_user_link WHERE session_id = ? AND user_id = ? \
         AND participant_role = 'MENTEE' ORDER BY id LIMIT 1 FOR UPDATE",
    )
    .bind(&session)
    .bind(user.id())
    .fetch_optional(&mut *tx)
    .await?;
    let (link, attendance) = found.ok_or_else(|| ApiError::coded(404, "You are not a participant of this session."))?;
    crate::form::strict(&body, &["feedback", "rating"])?;
    let mut e = Errors::default();
    let sent_feedback = body.get("feedback").is_some();
    let text = keep(&mut e, "feedback", long_text(&body, "feedback", 5000));
    let rating = keep(&mut e, "rating", sent_int(&body, "rating", 0, 32767));
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    let text = text.flatten();
    let rating = rating.flatten();
    feedback_rules(sent_feedback.then_some(text.as_deref()), rating, &attendance)?;
    let mut set: Set = Vec::new();
    if sent_feedback {
        set.push(("feedback", Arg::MaybeStr(text)));
    }
    if let Some(r) = rating {
        set.push(("rating", Arg::MaybeStr(r.map(|r| r.to_string()))));
    }
    write(&mut tx, &link, set).await?;
    let row = by_id(&mut tx, &link).await?.ok_or_else(|| ApiError::internal(anyhow::anyhow!("lost {link}")))?;
    tx.commit().await?;
    Ok(ok_with(&Message::general("Feedback submitted successfully."), &row.json()))
}
