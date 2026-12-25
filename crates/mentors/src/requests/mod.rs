//! Learners' session requests (Django
//! api/dashboard/mentor/student_requests_views.py,
//! `StudentSessionRequestSerializer` and
//! `StudentSessionRequestListSerializer`, serializers.py:2146-2337): the
//! request, the learner's own list and the mentor's list here, the
//! mentor's decision in [`verify`].
//!
//! A request is checked and written under the learner's user row lock, so a
//! double submit makes one request. A mentor sees the requests they may
//! decide: every one with the global scope, otherwise those of the interest
//! groups they hold a grant on (W4-MEN-9).

pub mod verify;

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::auth::AuthUser;
use platform::db::lock_user;
use platform::envelope::{ApiResult, Message, ok_with};
use platform::form::{Body, CharSpec, Errors};
use platform::paged::{self, List};
use platform::pagination::{PageQuery, query_last};
use platform::sql::{Arg, Where, marks};
use platform::time::{drf_datetime, now_micros};
use serde_json::{Value, json};

use crate::model::Tier;
use crate::sessions::audience::SORT;
use crate::sessions::create::KINDS;
use crate::sessions::form::{self, START_BEFORE_END, START_IN_FUTURE, field, general, keep, mode_errors, present};
use crate::sessions::store::{self, Draft, new_id};
use crate::sessions::{Kind, REQUESTED};
use crate::{MentorsState, access, scopes};

/// The `FROM` of the request lists.
pub const FROM: &str = "FROM mentorship_session s LEFT JOIN `user` r ON r.id = s.requested_by";

/// `StudentSessionRequestListSerializer`'s columns.
pub const SELECT: &str = "SELECT s.id, UPPER(s.session_type) AS session_type, s.entity_id, \
     COALESCE(ig.name, o.title) AS entity_name, s.title, s.description, s.mode, s.starts_at, s.ends_at, \
     s.meeting_link, s.venue, s.max_participants, s.status, s.requested_by AS requested_by_id, \
     r.full_name AS requested_by_name, r.muid AS requested_by_muid, s.created_at \
     FROM mentorship_session s LEFT JOIN `user` r ON r.id = s.requested_by \
     LEFT JOIN interest_group ig ON ig.id = s.entity_id AND s.session_type = 'IG_SESSION' \
     LEFT JOIN organization o ON o.id = s.entity_id AND s.session_type IN ('CAMPUS_SESSION', 'COMPANY_SESSION')";

/// One request.
#[derive(Debug, sqlx::FromRow)]
pub struct Row {
    id: String,
    session_type: String,
    entity_id: Option<String>,
    entity_name: Option<String>,
    title: String,
    description: Option<String>,
    mode: String,
    starts_at: NaiveDateTime,
    ends_at: NaiveDateTime,
    meeting_link: Option<String>,
    venue: Option<String>,
    max_participants: Option<i32>,
    status: String,
    requested_by_id: Option<String>,
    requested_by_name: Option<String>,
    requested_by_muid: Option<String>,
    created_at: NaiveDateTime,
}

impl Row {
    /// The list item; the requester's name and μID are left out when there
    /// is no requester, as DRF skips a missing source.
    pub fn json(&self) -> Value {
        let mut v = json!({
            "id": self.id,
            "session_type": self.session_type,
            "entity_id": self.entity_id,
            "entity_name": self.entity_name,
            "title": self.title,
            "description": self.description,
            "mode": self.mode,
            "starts_at": drf_datetime(self.starts_at),
            "ends_at": drf_datetime(self.ends_at),
            "meeting_link": self.meeting_link,
            "venue": self.venue,
            "max_participants": self.max_participants,
            "status": self.status,
            "requested_by_id": self.requested_by_id,
            "requested_by_name": self.requested_by_name,
            "requested_by_muid": self.requested_by_muid,
            "created_at": drf_datetime(self.created_at),
        });
        if self.requested_by_id.is_none()
            && let Value::Object(map) = &mut v
        {
            map.shift_remove("requested_by_name");
            map.shift_remove("requested_by_muid");
        }
        v
    }
}

/// One page of requests matching `w`.
async fn page(st: &MentorsState, raw: Option<&str>, w: &Where) -> ApiResult<Response> {
    let list = List { count_from: FROM, select: SELECT, sort: SORT, tiebreak: "s.id", default_order: "s.id ASC" };
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let data: Vec<Value> = page.rows.iter().map(Row::json).collect();
    Ok(paged::respond(&data, &page.pagination))
}

/// The refusal of a request for a campus or company session.
pub const IG_ONLY: &str =
    "Only Interest Group sessions can be requested. Company- and campus-scoped sessions are not supported.";

/// The keys of `StudentSessionRequestSerializer`.
pub const REQUEST_KEYS: &[&str] = &[
    "id",
    "session_type",
    "entity_id",
    "title",
    "description",
    "mode",
    "starts_at",
    "ends_at",
    "meeting_link",
    "venue",
    "max_participants",
];

/// POST `session/student/request/`.
///
/// # Errors
/// DRF's field errors, Django's refusals, or a failed write.
pub async fn create(
    State(st): State<MentorsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let body = Body::parse(&headers, &bytes)?;
    crate::form::strict(&body, REQUEST_KEYS)?;
    let mut e = Errors::default();
    let kind =
        keep(&mut e, "session_type", present(&body, "session_type", |v| crate::form::choice(v, &KINDS))).flatten();
    let entity = keep(&mut e, "entity_id", body.char("entity_id", &CharSpec::optional(36), false)).flatten();
    let f = form::fields(&body, false, &mut e);
    if !e.is_empty() {
        return Err(e.into_message_error());
    }
    let (Some(title), Some(starts_at), Some(ends_at)) = (f.title.clone(), f.starts_at, f.ends_at) else {
        return Err(general(START_BEFORE_END));
    };
    let now = now_micros();
    if starts_at <= now {
        return Err(field("starts_at", START_IN_FUTURE));
    }
    if starts_at >= ends_at {
        return Err(general(START_BEFORE_END));
    }
    if kind != Some("IG_SESSION") {
        return Err(field("session_type", IG_ONLY));
    }
    let me = user.id();
    let mut tx = st.core.pool.begin().await?;
    let _held = lock_user(&mut tx, me).await?;
    let member: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_ig_link WHERE user_id = ? AND ig_id <=> ? AND is_active = 1)",
    )
    .bind(me)
    .bind(entity.as_deref())
    .fetch_one(&mut *tx)
    .await?;
    if !member {
        return Err(field("entity_id", "You are not a member of this Interest Group."));
    }
    let venue = f.venue.clone().flatten();
    let link = f.meeting_link.clone().flatten();
    if let Some(e) = mode_errors(f.mode, venue.as_deref(), link.as_deref()) {
        return Err(e.into_message_error());
    }
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM mentorship_session WHERE requested_by = ? AND entity_id <=> ? AND title = ? \
         AND starts_at = ? AND status = 'REQUESTED' AND is_deleted = 0)",
    )
    .bind(me)
    .bind(entity.as_deref())
    .bind(&title)
    .bind(starts_at)
    .fetch_one(&mut *tx)
    .await?;
    if pending {
        return Err(general(
            "You already have a pending request for a session with the same title and start time for this entity.",
        ));
    }
    let d = Draft {
        id: new_id(),
        kind: Kind::Ig,
        entity_id: entity,
        title,
        description: f.description.clone().flatten(),
        mode: f.mode.unwrap_or("ONLINE"),
        starts_at,
        ends_at,
        meeting_link: link,
        venue,
        status: REQUESTED,
        max_participants: f.max_participants.flatten(),
        rule: None,
        parent: None,
        created_by: me.to_owned(),
        approved: false,
        requested_by: Some(me.to_owned()),
    };
    store::insert(&mut tx, std::slice::from_ref(&d), now).await?;
    store::add_links(&mut tx, &[d.id.as_str()], me, "MENTEE", now).await?;
    tx.commit().await?;
    Ok(ok_with(
        &Message::general("Session request submitted successfully. A mentor will review your request shortly."),
        &json!({
            "id": d.id,
            "session_type": d.kind.as_str(),
            "entity_id": d.entity_id,
            "title": d.title,
            "description": d.description,
            "mode": d.mode,
            "starts_at": drf_datetime(d.starts_at),
            "ends_at": drf_datetime(d.ends_at),
            "meeting_link": d.meeting_link,
            "venue": d.venue,
            "max_participants": d.max_participants,
        }),
    ))
}

/// GET `session/student/my-requests/`: the caller's live requests, any
/// status (`status` filters).
///
/// # Errors
/// A failed query.
pub async fn mine(State(st): State<MentorsState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let mut w = Where::default();
    w.and("s.requested_by = ? AND s.is_deleted = 0", [Arg::Str(user.id().to_owned())]);
    if let Some(status) = query_last(raw.as_deref(), "status").filter(|v| !v.is_empty()) {
        w.and("s.status = ?", [Arg::Str(status)]);
    }
    w.search(&["s.title", "s.description"], PageQuery::parse(raw.as_deref()).search.as_deref());
    page(&st, raw.as_deref(), &w).await
}

/// The mentor list's scope term: every request with the global scope, the
/// IG requests of `groups` otherwise, none without either.
///
/// ```
/// use mentors::requests::scope_term;
/// assert_eq!(scope_term(true, &[]).0, "TRUE");
/// assert_eq!(scope_term(false, &[]).0, "FALSE");
/// let (sql, args) = scope_term(false, &["g1".into(), "g2".into()]);
/// assert!(sql.contains("IN (?, ?)") && args.len() == 2);
/// ```
pub fn scope_term(global: bool, groups: &[String]) -> (String, Vec<Arg>) {
    if global {
        return ("TRUE".into(), Vec::new());
    }
    if groups.is_empty() {
        return ("FALSE".into(), Vec::new());
    }
    let sql = format!("s.session_type = 'IG_SESSION' AND s.entity_id IN ({})", marks(groups.len()));
    (sql, groups.iter().cloned().map(Arg::Str).collect())
}

/// GET `session/student-requests/`.
///
/// # Errors
/// 403 without the Mentor role, or a failed query.
pub async fn for_mentor(
    State(st): State<MentorsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    access::mentor(&st, &user).await?;
    let mut conn = st.core.pool.acquire().await?;
    let held = scopes::of(&mut conn, user.id()).await?;
    drop(conn);
    let global = held.iter().any(|s| s.tier() == Some(Tier::Mentor));
    let groups: Vec<String> = scopes::ids(&held, Tier::Ig).into_iter().collect();
    let mut w = Where::default();
    w.and("s.status = 'REQUESTED' AND s.is_deleted = 0", []);
    let (term, args) = scope_term(global, &groups);
    w.and(term, args);
    w.search(&["s.title", "r.full_name"], PageQuery::parse(raw.as_deref()).search.as_deref());
    page(&st, raw.as_deref(), &w).await
}
