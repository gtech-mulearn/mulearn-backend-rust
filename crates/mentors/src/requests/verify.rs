//! PATCH `session/student-requests/{id}/verify/` (Django
//! `MentorStudentRequestVerifyAPI` and `_mentor_can_act`,
//! student_requests_views.py:191-297, `MentorStudentRequestVerifySerializer`,
//! serializers.py:2339-2455).
//!
//! The request row is locked first, so two mentors deciding at once decide
//! once. Approving schedules it as the mentor's own session (with the
//! mentor's row); rejecting leaves `updated_at` as Django's
//! `save(update_fields=...)` did.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok_message};
use platform::form::{Body, Errors, REQUIRED, datetime_field};
use platform::py;
use platform::sql::{Arg, execute};
use platform::time::{now_micros, whole_second};
use serde_json::Value;

use crate::form::{choice, text};
use crate::model::Tier;
use crate::sessions::form::{MODES, START_BEFORE_END, START_IN_FUTURE, field, general, keep, mode_errors};
use crate::sessions::store;
use crate::{MentorsState, access, scopes};

/// The request as the decision reads it.
#[derive(Debug, sqlx::FromRow)]
struct Request {
    session_type: String,
    entity_id: Option<String>,
    mode: String,
    starts_at: NaiveDateTime,
    ends_at: NaiveDateTime,
    meeting_link: Option<String>,
    venue: Option<String>,
}

/// A nullable value, `None` for missing or null.
fn nullable<T>(body: &Body, key: &str, read: impl Fn(&Value) -> Result<T, String>) -> Result<Option<T>, String> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => read(v).map(Some),
    }
}

/// Python's `a or b`: `a` unless it is empty.
fn or_else(sent: Option<String>, stored: Option<String>) -> String {
    sent.filter(|v| !v.is_empty()).or(stored).unwrap_or_default()
}

/// The PATCH.
///
/// # Errors
/// The gates, Django's coded 404 and 403, DRF's errors, the approval
/// checks, or a failed write.
pub async fn verify(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    access::active_mentor(&st, &user).await?;
    let body = Body::parse(&headers, &bytes)?;
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let found: Option<Request> = sqlx::query_as(
        "SELECT session_type, entity_id, mode, starts_at, ends_at, meeting_link, venue FROM mentorship_session \
         WHERE id = ? AND status = 'REQUESTED' AND is_deleted = 0 FOR UPDATE",
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?;
    let r = found.ok_or_else(|| ApiError::coded(404, "Session request not found or is not in REQUESTED status."))?;
    let global = scopes::holds(&mut tx, me, Tier::Mentor, None).await?;
    let group = r.session_type.eq_ignore_ascii_case("IG_SESSION")
        && scopes::holds(&mut tx, me, Tier::Ig, r.entity_id.as_deref()).await?;
    if !global && !group {
        return Err(ApiError::coded(403, "You do not have permission to act on this session request."));
    }
    crate::form::strict(&body, &["status", "starts_at", "ends_at", "mode", "meeting_link", "venue"])?;
    let mut e = Errors::default();
    let action = keep(
        &mut e,
        "status",
        match body.get("status") {
            None => Err(REQUIRED.to_owned()),
            Some(v) => choice(v, &["APPROVED", "REJECTED"]),
        },
    );
    let starts = keep(&mut e, "starts_at", nullable(&body, "starts_at", datetime_field)).flatten();
    let ends = keep(&mut e, "ends_at", nullable(&body, "ends_at", datetime_field)).flatten();
    let mode = keep(&mut e, "mode", nullable(&body, "mode", |v| choice(v, &MODES))).flatten();
    let link = keep(&mut e, "meeting_link", text(&body, "meeting_link", 500, true)).flatten();
    let venue = keep(&mut e, "venue", text(&body, "venue", 255, true)).flatten();
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    let now = now_micros();
    if action == Some("REJECTED") {
        sqlx::query("UPDATE mentorship_session SET status = 'REJECTED', updated_by = ? WHERE id = ?")
            .bind(me)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(ok_message("Session request rejected."));
    }
    let start = starts.unwrap_or(r.starts_at);
    if start <= now {
        return Err(field("starts_at", START_IN_FUTURE));
    }
    if start >= ends.unwrap_or(r.ends_at) {
        return Err(general(START_BEFORE_END));
    }
    let shown_venue = or_else(venue.clone(), r.venue.clone());
    let shown_link = or_else(link.clone(), r.meeting_link.clone());
    let effective_mode = mode.unwrap_or(r.mode.as_str());
    if let Some(e) = mode_errors(Some(effective_mode), Some(py::strip(&shown_venue)), Some(py::strip(&shown_link))) {
        return Err(e.into_message_error());
    }
    let mut set = String::new();
    let mut args = Vec::new();
    let mut put = |column: &str, v: Option<Arg>| {
        if let Some(v) = v {
            set.push_str(column);
            set.push_str(" = ?, ");
            args.push(v);
        }
    };
    put("starts_at", starts.map(Arg::Time));
    put("ends_at", ends.map(Arg::Time));
    put("mode", mode.map(|m| Arg::Str(m.into())));
    put("meeting_link", link.map(Arg::Str));
    put("venue", venue.map(Arg::Str));
    // `approved_at` is Django's `get_current_utc_time()`: whole seconds.
    let approved = Arg::Time(whole_second(now));
    args.extend([Arg::Str(me.into()), approved, Arg::Str(me.into()), Arg::Str(me.into()), Arg::Time(now)]);
    args.push(Arg::Str(id.clone()));
    let sql = format!(
        "UPDATE mentorship_session SET {set}status = 'SCHEDULED', approved_by = ?, approved_at = ?, created_by = ?, \
         updated_by = ?, updated_at = ? WHERE id = ?"
    );
    execute(&mut tx, sql, args).await?;
    if !store::seated_as(&mut tx, &id, me, "MENTOR").await? {
        store::add_links(&mut tx, &[id.as_str()], me, "MENTOR", now).await?;
    }
    tx.commit().await?;
    Ok(ok_message("Session request approved and scheduled. You can manage it from your sessions dashboard."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_value_falls_back_as_python_or_does() {
        assert_eq!(or_else(Some(String::new()), Some("Hall".into())), "Hall");
        assert_eq!(or_else(Some("Room".into()), Some("Hall".into())), "Room");
        assert_eq!(or_else(None, None), "");
        let body = crate::test_body(serde_json::json!({"starts_at": null, "mode": "X"}));
        assert_eq!(nullable(&body, "starts_at", datetime_field), Ok(None));
        assert_eq!(nullable(&body, "ends_at", datetime_field), Ok(None));
        assert!(nullable(&body, "mode", |v| choice(v, &MODES)).is_err());
    }
}
