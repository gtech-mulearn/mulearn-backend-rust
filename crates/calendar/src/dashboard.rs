//! `GET dashboard/calendar/events/` (`dashboard_calendar_view.py::DashboardCalendarAPI`):
//! the calendar of the dashboard and the app.
//!
//! The window is a month (`month=march&year=2026`) or a date range
//! (`start_date`, `end_date`, both included, at most 93 days), see
//! [`crate::window::dashboard`]. The answer is
//! `{events: {upcoming, ongoing, completed}, sessions: {…}}`:
//! - events the viewer may see ([`::events::visibility`]) that overlap the
//!   window, by status, at most 100 per bucket;
//! - for a mentor (a verified `Mentor` role, or an active scope grant on an
//!   approved application with an active mentor profile), the sessions they
//!   lead as `MENTOR` that overlap the window, in the buckets of
//!   [`crate::buckets`], at most 100 each; empty lists for everyone else.
//!
//! `status` (`upcoming`, `ongoing`, `completed`, any case) keeps one bucket
//! of each; any other value empties both.
//!
//! What differs from Django:
//! - events follow the one visibility rule (W1-B33);
//! - a token that is sent and refused gets 403/1000, not 401 (W1-B11,
//!   [ADR 0031](../../../docs/adr/0031-bad-token-on-dashboard-calendar-is-403-1000.md));
//! - lists break ties on the id.

use ::events::visibility::{self, Viewer};
use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::{Datelike, NaiveDateTime, Utc};
use platform::Core;
use platform::auth::MaybeUserStrict;
use platform::bind_args;
use platform::envelope::{self, ApiError, ApiResult};
use platform::pagination::query_last;
use platform::sql::{Arg, Where};
use serde::Serialize;

use crate::CalendarState;
use crate::buckets::{Bucket, Buckets};
use crate::events::{FROM, LISTED, Row, SELECT};
use crate::sessions::{self, Links};
use crate::window;

/// Most items per bucket.
pub const CAP: usize = 100;
/// `RoleType.MENTOR`.
const MENTOR: &str = "Mentor";

#[derive(Serialize)]
struct Answer<'a> {
    events: Buckets<crate::events::Item>,
    sessions: Buckets<sessions::Item<'a>>,
}

/// Whether the user gets their sessions (Django's `_detect_user_role` ==
/// "mentor"): a verified, active `Mentor` role link, or an active scope grant
/// on an `APPROVED` application whose user has an active mentor profile.
pub async fn is_mentor(core: &Core, user_id: &str) -> Result<bool, ApiError> {
    if core.permissions.roles(user_id).await?.contains(MENTOR) {
        return Ok(true);
    }
    let grant: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM mentor_scope_grant g
         JOIN mentor_application a ON a.id = g.application_id
         JOIN user_mentor m ON m.user_id = a.user_id
         WHERE a.user_id = ? AND a.status = 'APPROVED' AND m.is_active = 1 AND g.is_active = 1
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(&core.pool)
    .await?;
    Ok(grant.is_some())
}

/// Events `viewer` may see in `wanted` buckets that overlap `[start, end)`,
/// at most `cap` per bucket.
pub async fn event_buckets(
    core: &Core,
    viewer: &Viewer,
    wanted: &[Bucket],
    (start, end): (NaiveDateTime, NaiveDateTime),
    cap: usize,
) -> Result<Buckets<crate::events::Item>, ApiError> {
    if wanted.is_empty() {
        return Ok(Buckets::default());
    }
    let statuses: Vec<String> = wanted.iter().map(|b| format!("'{}'", b.event_status())).collect();
    let mut w = Where::default();
    w.and(LISTED, []);
    visibility::condition(viewer, &mut w);
    w.and(format!("e.status IN ({})", statuses.join(", ")), []);
    w.and("e.start_datetime < ? AND e.end_datetime > ?", [Arg::Time(end), Arg::Time(start)]);
    // The first 100 of each status (each status is one bucket).
    let sql = format!(
        "SELECT * FROM (
           {SELECT}, ROW_NUMBER() OVER (PARTITION BY e.status ORDER BY e.start_datetime, e.id) AS n
           {FROM}
           WHERE {}
         ) t WHERE t.n <= {cap} ORDER BY t.start_datetime, t.id",
        w.sql()
    );
    let rows: Vec<Row> = bind_args!(sqlx::query_as(sqlx::AssertSqlSafe(sql)), w.args()).fetch_all(&core.pool).await?;
    Ok(crate::events::bucketed(rows))
}

/// `GET dashboard/calendar/events/`.
pub async fn calendar(
    State(st): State<CalendarState>,
    MaybeUserStrict(user): MaybeUserStrict,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let now = Utc::now().naive_utc();
    let raw = raw.as_deref();
    let (start, end) = window::dashboard(raw, now.year())?;
    let filter = query_last(raw, "status").filter(|s| !s.is_empty()).map(|s| s.to_lowercase());
    let wanted: Vec<Bucket> =
        Bucket::ALL.into_iter().filter(|b| filter.as_deref().is_none_or(|f| Bucket::named(f) == Some(*b))).collect();
    let viewer = Viewer::of(&st.core.pool, user.as_ref()).await?;
    let led = async {
        let Some(u) = user.as_ref().filter(|_| !wanted.is_empty()) else { return Ok(Vec::new()) };
        if !is_mentor(&st.core, u.id()).await? {
            return Ok(Vec::new());
        }
        let filter = format!(
            "s.id IN (SELECT ml.session_id FROM mentorship_session_user_link ml
                      WHERE ml.user_id = ? AND ml.participant_role = 'MENTOR')
             AND s.is_deleted = 0 AND s.starts_at < ? AND s.ends_at > ? AND s.status IN ({})",
            sessions::statuses_sql(&wanted)
        );
        let args = [Arg::Str(u.id().to_owned()), Arg::Time(end), Arg::Time(start)];
        sessions::load(&st.core.pool, &filter, &args).await
    };
    let (events, session_rows) = tokio::try_join!(event_buckets(&st.core, &viewer, &wanted, (start, end), CAP), led)?;
    // The sessions are the viewer's own, so every meeting link shows.
    let mut sessions = sessions::bucketed(&session_rows, now, &Links::All, CAP);
    for b in Bucket::ALL.into_iter().filter(|b| !wanted.contains(b)) {
        sessions.list(b).clear();
    }
    Ok(envelope::ok(&Answer { events, sessions }))
}
