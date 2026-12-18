//! The public mentorship session calendars
//! (`calendar_view.py`: `IGMentorSessionCalendar`, `CampusMentorSessionCalendar`,
//! `CompanySessionCalendar`), and the session loader the dashboard calendar
//! shares.
//!
//! `GET calendar/ig-mentor/{id}/sessions/`, `calendar/campus-mentor/{id}/sessions/`
//! and `calendar/company/{id}/sessions/` answer
//! `{upcoming, ongoing, completed}`, each a list of
//! `{id, title, description, mode, starts_at, ends_at, status, meeting_link,
//! venue, mentor_name, mentee_count}` (`MentorshipSessionCalendarSerializer`).
//! An unknown id is 400 `Interest Group not found`, `Campus not found` or
//! `Company org not found`. `month=YYYY-MM` keeps sessions starting in that
//! UTC month; `status` keeps one status (any case).
//!
//! What differs from Django:
//! - statuses and buckets follow the dashboard calendar, so requests and
//!   pending sessions are not shown (W1-B8, [`crate::buckets`]);
//! - a malformed month is a 400, and the order breaks ties on the id
//!   (W1-B9);
//! - the id is trimmed for the session filter too, not only for the lookup
//!   (W1-B10);
//! - answers are cached per calendar, month and status for 60 s, and one
//!   client may call the public calendars 60 times a minute (W1-B9).
//!
//! The meeting link is shown only to verified Admins, the session's creator,
//! the user who requested it, and its participants (Django's
//! `meeting_link_context`); everyone else gets `null`.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use chrono::{NaiveDateTime, Utc};
use platform::Core;
use platform::auth::{AuthUser, MaybeUser};
use platform::bind_args;
use platform::client_ip::ClientIp;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::query_last;
use platform::permission::role;
use platform::sql::Arg;
use platform::time::drf_datetime;
use serde::Serialize;
use sqlx::MySqlPool;

use crate::buckets::{self, Bucket, Buckets, SHOWN_SESSION_STATUSES};
use crate::window::{self, Month};
use crate::{CalendarState, Entity};

/// The cache key of one public session calendar answer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    entity: Entity,
    /// Trimmed and lower-cased: the database compares ids without case.
    id: String,
    month: Option<Month>,
    /// Upper-cased, as Django sends it.
    status: Option<String>,
}

/// One session, ready to bucket and show.
#[derive(Debug)]
pub struct Session {
    id: String,
    title: String,
    description: Option<String>,
    mode: String,
    starts_at: NaiveDateTime,
    starts_text: String,
    ends_text: String,
    status: String,
    meeting_link: Option<String>,
    venue: Option<String>,
    mentor_name: Option<String>,
    mentee_count: usize,
    /// Who may see the meeting link: creator, requester and participants,
    /// trimmed and lower-cased.
    members: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    title: String,
    description: Option<String>,
    mode: String,
    starts_at: NaiveDateTime,
    ends_at: NaiveDateTime,
    status: String,
    meeting_link: Option<String>,
    venue: Option<String>,
    created_by: String,
    requested_by: Option<String>,
    creator_name: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Link {
    session_id: String,
    id: String,
    user_id: String,
    participant_role: String,
    full_name: String,
}

/// Django's `_norm`: ids compare trimmed and without case.
fn norm(id: &str) -> String {
    id.trim().to_lowercase()
}

/// The sessions matching `filter` (a condition on `mentorship_session s`,
/// its values in `args`), ordered by start, then id, with their
/// participants: two queries, run together.
pub async fn load(pool: &MySqlPool, filter: &str, args: &[Arg]) -> Result<Vec<Session>, ApiError> {
    let sessions = format!(
        "SELECT s.id, s.title, s.description, s.mode, s.starts_at, s.ends_at, s.status, s.meeting_link, s.venue,
                s.created_by, s.requested_by, cu.full_name AS creator_name
         FROM mentorship_session s LEFT JOIN `user` cu ON cu.id = s.created_by
         WHERE {filter} ORDER BY s.starts_at, s.id"
    );
    let links = format!(
        "SELECT l.session_id, l.id, l.user_id, l.participant_role, u.full_name
         FROM mentorship_session_user_link l
         JOIN mentorship_session s ON s.id = l.session_id
         JOIN `user` u ON u.id = l.user_id
         WHERE {filter}"
    );
    let (rows, links): (Vec<Row>, Vec<Link>) = tokio::try_join!(
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sessions)), args).fetch_all(pool),
        bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(links)), args).fetch_all(pool),
    )?;
    let mut by_session: HashMap<String, Vec<Link>> = HashMap::new();
    for link in links {
        by_session.entry(norm(&link.session_id)).or_default().push(link);
    }
    Ok(rows
        .into_iter()
        .map(|r| {
            let links = by_session.get(&norm(&r.id)).map(Vec::as_slice);
            session(r, links)
        })
        .collect())
}

fn session(r: Row, links: Option<&[Link]>) -> Session {
    let links = links.unwrap_or_default();
    // `.first()` on the MENTOR links: the lowest link id.
    let mentor = links.iter().filter(|l| l.participant_role == "MENTOR").min_by(|a, b| a.id.cmp(&b.id));
    let mentor_name = mentor.map_or(r.creator_name, |l| Some(l.full_name.clone()));
    let mut members: Vec<String> = links.iter().map(|l| norm(&l.user_id)).collect();
    members.push(norm(&r.created_by));
    members.extend(r.requested_by.as_deref().map(norm));
    Session {
        mentee_count: links.iter().filter(|l| l.participant_role == "MENTEE").count(),
        starts_text: drf_datetime(r.starts_at),
        ends_text: drf_datetime(r.ends_at),
        id: r.id,
        title: r.title,
        description: r.description,
        mode: r.mode,
        starts_at: r.starts_at,
        status: r.status,
        meeting_link: r.meeting_link,
        venue: r.venue,
        mentor_name,
        members,
    }
}

/// Whose meeting links a viewer may see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Links {
    /// Every link (a verified Admin, or the dashboard calendar's own sessions).
    All,
    /// Links of sessions this user (normalised id) created, requested or
    /// takes part in.
    Of(String),
    /// None (anonymous).
    None,
}

impl Links {
    /// What `user` may see.
    pub async fn of(core: &Core, user: Option<&AuthUser>) -> Result<Self, ApiError> {
        let Some(user) = user else { return Ok(Self::None) };
        if core.permissions.roles(user.id()).await?.contains(role::ADMINS) {
            return Ok(Self::All);
        }
        Ok(Self::Of(norm(user.id())))
    }

    fn shows(&self, s: &Session) -> bool {
        match self {
            Self::All => true,
            Self::Of(me) => s.members.iter().any(|m| m == me),
            Self::None => false,
        }
    }
}

/// One session in an answer.
#[derive(Debug, Serialize)]
pub struct Item<'a> {
    id: &'a str,
    title: &'a str,
    description: Option<&'a str>,
    mode: &'a str,
    starts_at: &'a str,
    ends_at: &'a str,
    status: &'a str,
    meeting_link: Option<&'a str>,
    venue: Option<&'a str>,
    mentor_name: Option<&'a str>,
    mentee_count: usize,
}

impl Session {
    /// Rough size in bytes, for the cache's weigher.
    pub fn weight(&self) -> u32 {
        let text = [Some(&self.title), self.description.as_ref(), self.meeting_link.as_ref(), self.venue.as_ref()]
            .into_iter()
            .flatten()
            .chain(&self.members)
            .chain(self.mentor_name.as_ref())
            .map(String::len)
            .sum::<usize>();
        u32::try_from(text + 256).unwrap_or(u32::MAX)
    }

    fn item(&self, links: &Links) -> Item<'_> {
        Item {
            id: &self.id,
            title: &self.title,
            description: self.description.as_deref(),
            mode: &self.mode,
            starts_at: &self.starts_text,
            ends_at: &self.ends_text,
            status: &self.status,
            meeting_link: self.meeting_link.as_deref().filter(|_| links.shows(self)),
            venue: self.venue.as_deref(),
            mentor_name: self.mentor_name.as_deref(),
            mentee_count: self.mentee_count,
        }
    }
}

/// `sessions` in their buckets at `now`, at most `cap` per bucket.
pub fn bucketed<'a>(sessions: &'a [Session], now: NaiveDateTime, links: &Links, cap: usize) -> Buckets<Item<'a>> {
    let mut out = Buckets::default();
    for s in sessions {
        if let Some(b) = buckets::session(&s.status, s.starts_at, now) {
            out.push(b, s.item(links), cap);
        }
    }
    out
}

/// The statuses a set of buckets can hold, as SQL text.
pub fn statuses_sql(wanted: &[Bucket]) -> String {
    let mut list: Vec<&str> = wanted.iter().flat_map(|b| b.session_statuses().iter().copied()).collect();
    list.sort_unstable();
    list.dedup();
    list.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(", ")
}

async fn build(pool: &MySqlPool, key: &Key) -> Result<Option<Arc<[Session]>>, ApiError> {
    let Some(entity_id) = key.entity.find(pool, &key.id).await? else { return Ok(None) };
    let shown = SHOWN_SESSION_STATUSES.map(|s| format!("'{s}'")).join(", ");
    let mut filter = format!("s.session_type = ? AND s.entity_id = ? AND s.is_deleted = 0 AND s.status IN ({shown})");
    let mut args = vec![Arg::Str(key.entity.session_type().to_owned()), Arg::Str(entity_id)];
    if let Some(month) = key.month {
        let (start, end) = month.bounds();
        filter.push_str(" AND s.starts_at >= ? AND s.starts_at < ?");
        args.extend([Arg::Time(start), Arg::Time(end)]);
    }
    if let Some(status) = &key.status {
        filter.push_str(" AND s.status = ?");
        args.push(Arg::Str(status.clone()));
    }
    Ok(Some(load(pool, &filter, &args).await?.into()))
}

async fn calendar(
    st: &CalendarState,
    entity: Entity,
    client: &str,
    user: Option<&AuthUser>,
    id: &str,
    raw: Option<&str>,
) -> ApiResult<Response> {
    st.limiter.check(client)?;
    let id = norm(id);
    let month = match window::public_month(raw) {
        Ok(month) => month,
        // Django looked the calendar up before reading the month.
        Err(bad) => {
            return Err(match entity.find(&st.core.pool, &id).await? {
                Some(_) => bad,
                None => ApiError::bad(entity.session_missing()),
            });
        }
    };
    let status = query_last(raw, "status").filter(|s| !s.is_empty()).map(|s| s.to_uppercase());
    let key = Key { entity, id, month, status };
    let pool = st.core.pool.clone();
    let found = st
        .sessions
        .try_get_with(key.clone(), async move { build(&pool, &key).await })
        .await
        .map_err(|e: Arc<ApiError>| ApiError::internal(anyhow::anyhow!("session calendar: {e}")))?;
    let Some(sessions) = found else { return Err(ApiError::bad(entity.session_missing())) };
    // The Admin check is skipped when no session has a link to show.
    let any_link = sessions.iter().any(|s| s.meeting_link.is_some());
    let links = if any_link { Links::of(&st.core, user).await? } else { Links::None };
    Ok(envelope::ok(&bucketed(&sessions, Utc::now().naive_utc(), &links, usize::MAX)))
}

/// `GET calendar/ig-mentor/{id}/sessions/`.
pub async fn ig(
    State(st): State<CalendarState>,
    ClientIp(ip): ClientIp,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    calendar(&st, Entity::Ig, &ip.to_string(), user.as_ref(), &id, raw.as_deref()).await
}

/// `GET calendar/campus-mentor/{id}/sessions/`.
pub async fn campus(
    State(st): State<CalendarState>,
    ClientIp(ip): ClientIp,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    calendar(&st, Entity::College, &ip.to_string(), user.as_ref(), &id, raw.as_deref()).await
}

/// `GET calendar/company/{id}/sessions/`.
pub async fn company(
    State(st): State<CalendarState>,
    ClientIp(ip): ClientIp,
    MaybeUser(user): MaybeUser,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    calendar(&st, Entity::Company, &ip.to_string(), user.as_ref(), &id, raw.as_deref()).await
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;
