//! Session participants (Django api/dashboard/mentor/participant_views.py
//! and `ParticipantListSerializer`, serializers.py:1707-1781): the
//! learner's history and the mentor's participant list here, joining and
//! adding in [`seat`], the mentor's record and the mentee's feedback in
//! [`record`].
//!
//! Rows name the session's entity for every kind (W4-MEN-16) and leave
//! deleted sessions out (W4-MEN-14).

pub mod record;
pub mod seat;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap};
use platform::sql::{Arg, Where};
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::{MentorsState, access};

/// The `FROM` of the participant lists.
pub const FROM: &str = "FROM mentorship_session_user_link l JOIN `user` u ON u.id = l.user_id \
     JOIN mentorship_session s ON s.id = l.session_id";

/// `ParticipantListSerializer`'s columns.
pub const SELECT: &str = "SELECT l.id, l.session_id, l.user_id, u.full_name AS user_full_name, u.muid AS mu_id, \
     l.participant_role, l.attendance_status, l.progress_note, l.feedback, l.contributed_minutes, l.created_at, \
     s.title AS session_title, s.starts_at AS session_starts_at, s.ends_at AS session_ends_at, \
     s.mode AS session_mode, s.meeting_link AS session_meeting_link, s.venue AS session_venue, \
     s.status AS session_status, s.entity_id AS session_entity_id, UPPER(s.session_type) AS session_type, \
     COALESCE(ig.name, o.title) AS session_entity_name \
     FROM mentorship_session_user_link l JOIN `user` u ON u.id = l.user_id \
     JOIN mentorship_session s ON s.id = l.session_id \
     LEFT JOIN interest_group ig ON ig.id = s.entity_id AND s.session_type = 'IG_SESSION' \
     LEFT JOIN organization o ON o.id = s.entity_id AND s.session_type IN ('CAMPUS_SESSION', 'COMPANY_SESSION')";

/// One participant row with its session.
#[derive(Debug, sqlx::FromRow)]
pub struct Row {
    /// Link id.
    pub id: String,
    /// Session.
    pub session_id: String,
    /// User.
    pub user_id: String,
    /// User's name.
    pub user_full_name: Option<String>,
    /// User's μID.
    pub mu_id: Option<String>,
    /// MENTOR, MENTEE or CO_MENTOR.
    pub participant_role: String,
    /// INVITED, ATTENDED or ABSENT.
    pub attendance_status: String,
    /// The mentor's note.
    pub progress_note: Option<String>,
    /// The mentee's feedback.
    pub feedback: Option<String>,
    /// Minutes given.
    pub contributed_minutes: Option<i32>,
    /// Joined.
    pub created_at: NaiveDateTime,
    /// Session title.
    pub session_title: String,
    /// Session start.
    pub session_starts_at: NaiveDateTime,
    /// Session end.
    pub session_ends_at: NaiveDateTime,
    /// Session mode.
    pub session_mode: String,
    /// Session link.
    pub session_meeting_link: Option<String>,
    /// Session venue.
    pub session_venue: Option<String>,
    /// Session status.
    pub session_status: String,
    /// Session entity.
    pub session_entity_id: Option<String>,
    /// Session kind.
    pub session_type: String,
    /// Session entity's name.
    pub session_entity_name: Option<String>,
}

impl Row {
    /// `ParticipantListSerializer`.
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "session_id": self.session_id,
            "user_id": self.user_id,
            "user_full_name": self.user_full_name,
            "mu_id": self.mu_id,
            "participant_role": self.participant_role,
            "attendance_status": self.attendance_status,
            "progress_note": self.progress_note,
            "feedback": self.feedback,
            "contributed_minutes": self.contributed_minutes,
            "created_at": drf_datetime(self.created_at),
            "session_title": self.session_title,
            "session_starts_at": drf_datetime(self.session_starts_at),
            "session_ends_at": drf_datetime(self.session_ends_at),
            "session_mode": self.session_mode,
            "session_meeting_link": self.session_meeting_link,
            "session_venue": self.session_venue,
            "session_status": self.session_status,
            "session_entity_id": self.session_entity_id,
            "session_type": self.session_type,
            "session_entity_name": self.session_entity_name,
        })
    }
}

/// The participant row `id`.
///
/// # Errors
/// A failed query.
pub async fn by_id(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Row>> {
    let sql = format!("{SELECT} WHERE l.id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await
}

/// One page of participant rows matching `w`.
async fn page(st: &MentorsState, raw: Option<&str>, w: &Where, sort: SortMap) -> ApiResult<Response> {
    let list = List { count_from: FROM, select: SELECT, sort, tiebreak: "l.id", default_order: "l.id ASC" };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Row::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// GET `session/participant/history/`: the caller's rows on live sessions.
///
/// # Errors
/// A failed query.
pub async fn history(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut w = Where::default();
    w.and("l.user_id = ? AND s.is_deleted = 0", [Arg::Str(user.id().to_owned())]);
    w.search(&["s.title", "l.participant_role"], PageQuery::parse(raw.as_deref()).search.as_deref());
    page(&st, raw.as_deref(), &w, SortMap(&[("created_at", &["l.created_at"])])).await
}

/// The refusal of the list to anyone but the session's creator.
pub const NOT_YOURS: &str = "You don't have permission to view participants for this session.";

/// GET `session/participant/list/{id}/`: the rows of one of the caller's
/// live sessions.
///
/// # Errors
/// 403 without the Mentor role, Django's coded 403, or a failed query.
pub async fn list(
    State(st): State<MentorsState>,
    user: AuthUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let own: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM mentorship_session WHERE id = ? AND created_by = ? AND is_deleted = 0)",
    )
    .bind(&id)
    .bind(user.id())
    .fetch_one(&mut *conn)
    .await?;
    if !own {
        return Err(ApiError::coded(403, NOT_YOURS));
    }
    let mut w = Where::default();
    w.and("l.session_id = ?", [Arg::Str(id)]);
    w.search(&["u.full_name", "u.muid"], PageQuery::parse(raw.as_deref()).search.as_deref());
    let sort = SortMap(&[("created_at", &["l.created_at"]), ("user_full_name", &["u.full_name"])]);
    page(&st, raw.as_deref(), &w, sort).await
}
