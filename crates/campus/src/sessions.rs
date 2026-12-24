//! `GET sessions/list/`: Django's `CampusSessionListAPI` (`api/dashboard/campus/session_views.py`) with the
//! mentor module's `SessionListSerializer` and `utils/meeting_links.py`.
//!
//! Any login with a verified College link (owner default Q-B1) sees the college's campus sessions that are
//! not deleted. A verified Admin, Campus Lead or Lead Enabler, or an approved campus mentor of the college,
//! sees every status and may filter by `status`; anyone else sees the scheduled ones only, and a session's
//! meeting link only when they created it, asked for it or take part in it (one query for the page). Without
//! a college the answer is Django's: HTTP 400 with `statusCode` 404.
//!
//! The session type is compared in SQL (the column folds case; Django read pre-1.91 lowercase values as the
//! new uppercase ones), so a stored `campus_session` is listed and named like `CAMPUS_SESSION` (W3-CMP-12).

use std::collections::HashSet;

use axum::Json;
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{NaiveDate, NaiveDateTime};
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::permission::role;
use platform::sql::{Arg, Where, fetch_in};
use platform::time::drf_datetime;
use serde::Serialize;
use serde_json::json;
use sqlx::FromRow;

use crate::CampusState;
use crate::staff::{self, prefix};

/// `sessions/list/`.
pub const PATH: &str = concat!(prefix!(), "sessions/list/");
/// Django's text for a caller without a college.
pub const NO_CAMPUS: &str = "You are not associated with any campus.";
/// The session type listed (and answered: the stored case does not matter).
pub const CAMPUS_SESSION: &str = "CAMPUS_SESSION";
/// The roles that see every status (Django's list; an Enabler is not one).
pub const ELEVATED: [&str; 3] = [role::ADMINS, role::CAMPUS_LEAD, role::LEAD_ENABLER];

/// The session list: Django's sort map, the session id as tiebreak and default order.
pub const SESSIONS: List<'static> = List {
    count_from: "FROM mentorship_session s",
    select: "SELECT s.id, s.entity_id, o.title AS entity_name, s.title, s.description, s.mode, s.starts_at, s.ends_at,
                    s.status, s.created_by AS created_by_id, cu.full_name AS created_by_name, s.created_at,
                    s.max_participants, s.meeting_link, s.venue, s.is_recurring, s.parent_session_id,
                    s.recurrence_type, s.recurrence_interval, s.recurrence_end_date, s.requested_by
               FROM mentorship_session s LEFT JOIN organization o ON o.id = s.entity_id
               LEFT JOIN `user` cu ON cu.id = s.created_by",
    sort: SortMap(&[("created_at", &["s.created_at"]), ("starts_at", &["s.starts_at"])]),
    tiebreak: "s.id",
    default_order: "s.id",
};

/// The router of this one route.
pub fn router() -> axum::Router<CampusState> {
    axum::Router::new().route(PATH, axum::routing::get(list))
}

#[derive(Debug, FromRow)]
struct Row {
    id: String,
    entity_id: Option<String>,
    entity_name: Option<String>,
    title: String,
    description: Option<String>,
    mode: String,
    starts_at: NaiveDateTime,
    ends_at: NaiveDateTime,
    status: String,
    created_by_id: String,
    created_by_name: Option<String>,
    created_at: NaiveDateTime,
    max_participants: Option<i32>,
    meeting_link: Option<String>,
    venue: Option<String>,
    is_recurring: Option<bool>,
    parent_session_id: Option<String>,
    recurrence_type: Option<String>,
    recurrence_interval: Option<i32>,
    recurrence_end_date: Option<NaiveDate>,
    requested_by: Option<String>,
}

/// One session as the list answers it (`SessionListSerializer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    id: String,
    entity_id: Option<String>,
    entity_name: Option<String>,
    session_type: &'static str,
    title: String,
    description: Option<String>,
    mode: String,
    starts_at: String,
    ends_at: String,
    status: String,
    created_by_id: String,
    created_by_name: Option<String>,
    created_at: String,
    max_participants: Option<i32>,
    meeting_link: Option<String>,
    venue: Option<String>,
    is_recurring: bool,
    parent_session_id: Option<String>,
    recurrence_type: Option<String>,
    recurrence_interval: Option<i32>,
    recurrence_end_date: Option<String>,
}

impl Item {
    fn new(r: Row, link: bool) -> Self {
        Self {
            id: r.id,
            entity_id: r.entity_id,
            entity_name: r.entity_name,
            session_type: CAMPUS_SESSION,
            title: r.title,
            description: r.description,
            mode: r.mode,
            starts_at: drf_datetime(r.starts_at),
            ends_at: drf_datetime(r.ends_at),
            status: r.status,
            created_by_id: r.created_by_id,
            created_by_name: r.created_by_name,
            created_at: drf_datetime(r.created_at),
            max_participants: r.max_participants,
            meeting_link: r.meeting_link.filter(|_| link),
            venue: r.venue,
            is_recurring: r.is_recurring.unwrap_or(false),
            parent_session_id: r.parent_session_id,
            recurrence_type: r.recurrence_type,
            recurrence_interval: r.recurrence_interval,
            recurrence_end_date: r.recurrence_end_date.map(|d| d.to_string()),
        }
    }
}

/// The college's sessions a caller sees: every status (or `status`) when `elevated`, else scheduled only.
///
/// ```
/// use campus::sessions::filter;
/// let w = filter("org", false, Some("status=CANCELLED"));
/// assert!(w.sql().contains("s.status = 'SCHEDULED'"));
/// let w = filter("org", true, Some("status=CANCELLED"));
/// assert!(w.sql().contains("s.status = ?"));
/// ```
pub fn filter(org: &str, elevated: bool, raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and("s.entity_id = ? AND s.session_type = 'CAMPUS_SESSION' AND s.is_deleted = 0", [Arg::Str(org.to_owned())]);
    if !elevated {
        w.and("s.status = 'SCHEDULED'", []);
    } else if let Some(status) = query_last(raw, "status").filter(|s| !s.is_empty()) {
        w.and("s.status = ?", [Arg::Str(status)]);
    }
    w.search(&["s.title", "s.description"], PageQuery::parse(raw).search.as_deref());
    w
}

/// Whether `user` may see the meeting link of a session they created or asked for, or take part in
/// (`joined`, normalised ids); ids compare without case, as MySQL compares them.
fn sees_link(user: &str, row: &Row, joined: &HashSet<String>) -> bool {
    let me = user.to_ascii_lowercase();
    row.created_by_id.eq_ignore_ascii_case(&me)
        || row.requested_by.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&me))
        || joined.contains(&row.id.to_ascii_lowercase())
}

/// `GET sessions/list/`.
///
/// # Errors
/// A failed query.
pub async fn list(State(st): State<CampusState>, user: AuthUser, RawQuery(raw): RawQuery) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let Some(org) = staff::college(pool, user.id()).await? else {
        let body = json!({"hasError": true, "statusCode": 404, "message": {"general": [NO_CAMPUS]}, "response": {}});
        return Ok((StatusCode::BAD_REQUEST, Json(body)).into_response());
    };
    let roles = st.core.permissions.roles(user.id()).await?;
    let elevated = ELEVATED.iter().any(|t| roles.contains(t))
        || crate::scope::campus_mentor(&mut *pool.acquire().await?, user.id(), &org).await?;
    let w = filter(&org, elevated, raw.as_deref());
    let page = SESSIONS.fetch::<Row>(pool, raw.as_deref(), &w.sql(), w.args()).await?;
    let joined: HashSet<String> = if elevated || page.rows.is_empty() {
        HashSet::new()
    } else {
        let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
        let rows: Vec<(String,)> = fetch_in(
            pool,
            "SELECT session_id FROM mentorship_session_user_link WHERE user_id = ? AND session_id IN ({ids})",
            &[Arg::Str(user.id().to_owned())],
            &ids,
        )
        .await?;
        rows.into_iter().map(|(id,)| id.to_ascii_lowercase()).collect()
    };
    let items: Vec<Item> = page
        .rows
        .into_iter()
        .map(|r| {
            let link = elevated || sees_link(user.id(), &r, &joined);
            Item::new(r, link)
        })
        .collect();
    Ok(paged::respond(&items, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> Row {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(9, 0, 0).unwrap();
        Row {
            id: "S1".into(),
            entity_id: Some("org".into()),
            entity_name: Some("College".into()),
            title: "Talk".into(),
            description: None,
            mode: "ONLINE".into(),
            starts_at: t,
            ends_at: t,
            status: "SCHEDULED".into(),
            created_by_id: "maker".into(),
            created_by_name: Some("Maker".into()),
            created_at: t,
            max_participants: None,
            meeting_link: Some("https://meet.x/1".into()),
            venue: None,
            is_recurring: Some(false),
            parent_session_id: None,
            recurrence_type: None,
            recurrence_interval: None,
            recurrence_end_date: chrono::NaiveDate::from_ymd_opt(2026, 2, 1),
            requested_by: Some("Asker".into()),
        }
    }

    #[test]
    fn the_link_is_for_its_people() {
        let none = HashSet::new();
        assert!(sees_link("MAKER", &row(), &none));
        assert!(sees_link("asker", &row(), &none));
        assert!(!sees_link("other", &row(), &none));
        assert!(sees_link("other", &row(), &HashSet::from(["s1".to_owned()])));
    }

    #[test]
    fn a_hidden_link_is_null() {
        let item = serde_json::to_value(Item::new(row(), false)).unwrap();
        assert_eq!(item["meeting_link"], serde_json::Value::Null);
        assert_eq!(item["session_type"], CAMPUS_SESSION);
        assert_eq!(item["recurrence_end_date"], "2026-02-01");
        assert_eq!(item["starts_at"], "2026-01-05T09:00:00Z");
        let item = serde_json::to_value(Item::new(row(), true)).unwrap();
        assert_eq!(item["meeting_link"], "https://meet.x/1");
        let keys: Vec<&str> = item.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 21);
        assert_eq!((keys[0], keys[3], keys[20]), ("id", "session_type", "recurrence_end_date"));
    }

    #[test]
    fn only_elevated_callers_filter_by_status() {
        let w = filter("org", true, Some("status="));
        assert_eq!(w.args(), [Arg::Str("org".into())]);
        let w = filter("org", false, Some("search=x"));
        assert_eq!(w.args().len(), 3);
    }
}
