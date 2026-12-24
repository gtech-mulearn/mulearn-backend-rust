//! `GET dashboard/home/learner/summary/` (`home/views.py::LearnerDashboardSummaryAPIView`):
//! `{stats, next_meeting, quick_action_counts}` of the caller.
//!
//! Django ran eight queries one after another, the wallet twice and the rank
//! as a range count over every wallet. Here the user's own numbers are one
//! query, and it runs at the same time as the role links, the counted days,
//! the next meeting and the job count; the rank is a binary search over the
//! shared leaderboard snapshot. What differs from Django:
//! - `rank` and `leaderboard_rank` are the profile rank, `null` where the
//!   profile shows none (W3-ENH-12);
//! - `streak_days` follows [`super::streak`] (W3-ENH-11), and
//!   `weekly_karma` sums approved logs only, as the profile does;
//! - `job_openings` counts the postings `public/jobs/` lists
//!   ([`platform::jobs`], W3-ENH-13).

use axum::extract::State;
use axum::response::Response;
use chrono::{Duration, NaiveDateTime, Utc};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::time::py_isoformat_utc;
use serde::Serialize;
use sqlx::MySqlPool;

use super::streak::{self, streak_days};
use crate::{ProfileState, karma, users};

/// The success line of `learner/summary/`.
pub const FETCHED: &str = "Learner dashboard summary fetched successfully";

/// The caller's wallet, approved karma of the last 7 days and accepted
/// circles: one row, none when the account is suspended or gone.
const FACTS: &str = concat!(
    "SELECT CAST(w.karma AS SIGNED) AS karma, w.updated_at AS wallet_updated, w.created_at AS wallet_created,
       (SELECT CAST(COALESCE(SUM(k.karma), 0) AS SIGNED) FROM karma_activity_log k
         WHERE k.user_id = u.id AND k.appraiser_approved = 1 AND k.created_at >= ?) AS weekly_karma,
       (SELECT COUNT(*) FROM user_circle_link l WHERE l.user_id = u.id AND l.accepted = 1) AS active_circles
FROM `user` u
LEFT JOIN wallet w ON w.user_id = u.id
WHERE u.id = ? AND ",
    platform::active_user!()
);

/// The first meeting from now on of a circle the caller has accepted,
/// earliest first, then by id.
const NEXT_MEETING: &str = "SELECT m.id, m.circle_id, lc.title AS circle_name, m.title, m.meet_time, m.duration,
       m.meet_link
FROM circle_meeting_log m
JOIN learning_circle lc ON lc.id = m.circle_id
WHERE m.meet_time >= ?
  AND EXISTS (SELECT 1 FROM user_circle_link l WHERE l.circle_id = m.circle_id AND l.user_id = ? AND l.accepted = 1)
ORDER BY m.meet_time, m.id
LIMIT 1";

/// The caller's own numbers.
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct Facts {
    /// Wallet karma; `None` without a wallet.
    pub karma: Option<i64>,
    /// Wallet `updated_at` (rank tie-break).
    pub wallet_updated: Option<NaiveDateTime>,
    /// Wallet `created_at` (rank tie-break).
    pub wallet_created: Option<NaiveDateTime>,
    /// Approved karma logged in the last 7 days.
    pub weekly_karma: i64,
    /// Accepted circle links.
    pub active_circles: i64,
}

/// One meeting row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MeetingRow {
    /// Meeting id.
    pub id: String,
    /// Its circle.
    pub circle_id: String,
    /// The circle's title.
    pub circle_name: String,
    /// Meeting title.
    pub title: String,
    /// Start (naive UTC).
    pub meet_time: NaiveDateTime,
    /// Minutes.
    pub duration: i32,
    /// Link, if any.
    pub meet_link: Option<String>,
}

/// `next_meeting`, in Django's key order.
#[derive(Debug, Serialize)]
struct NextMeeting {
    id: String,
    circle_id: String,
    circle_name: String,
    title: String,
    starts_at: String,
    duration_minutes: i32,
    meeting_link: Option<String>,
    rsvp_status: &'static str,
}

impl From<MeetingRow> for NextMeeting {
    fn from(m: MeetingRow) -> Self {
        Self {
            id: m.id,
            circle_id: m.circle_id,
            circle_name: m.circle_name,
            title: m.title,
            starts_at: py_isoformat_utc(m.meet_time),
            duration_minutes: m.duration,
            meeting_link: m.meet_link,
            rsvp_status: "joined",
        }
    }
}

#[derive(Debug, Serialize)]
struct Stats {
    weekly_karma: i64,
    total_karma: i64,
    rank: Option<u32>,
    active_circles: i64,
    streak_days: u32,
}

#[derive(Debug, Serialize)]
struct QuickActions {
    circles: i64,
    leaderboard_rank: Option<u32>,
    job_openings: i64,
}

/// The whole answer, in Django's key order.
#[derive(Debug, Serialize)]
struct Summary {
    stats: Stats,
    next_meeting: Option<NextMeeting>,
    quick_action_counts: QuickActions,
}

impl Summary {
    /// Puts the parts together: no wallet is `total_karma` 0, as Django.
    fn new(facts: &Facts, rank: Option<u32>, streak: u32, meeting: Option<MeetingRow>, jobs: i64) -> Self {
        Self {
            stats: Stats {
                weekly_karma: facts.weekly_karma,
                total_karma: facts.karma.unwrap_or(0),
                rank,
                active_circles: facts.active_circles,
                streak_days: streak,
            },
            next_meeting: meeting.map(NextMeeting::from),
            quick_action_counts: QuickActions {
                circles: facts.active_circles,
                leaderboard_rank: rank,
                job_openings: jobs,
            },
        }
    }
}

/// [`Facts`] of `user_id` at `now`; `None` for a suspended or erased account.
///
/// # Errors
/// The query fails.
pub async fn facts(pool: &MySqlPool, user_id: &str, now: NaiveDateTime) -> sqlx::Result<Option<Facts>> {
    sqlx::query_as(FACTS).bind(now - Duration::days(7)).bind(user_id).fetch_optional(pool).await
}

/// The next meeting of `user_id` at `now`.
///
/// # Errors
/// The query fails.
pub async fn next_meeting(pool: &MySqlPool, user_id: &str, now: NaiveDateTime) -> sqlx::Result<Option<MeetingRow>> {
    sqlx::query_as(NEXT_MEETING).bind(now).bind(user_id).fetch_optional(pool).await
}

/// The postings a learner can open at `now` ([`platform::jobs`]).
///
/// # Errors
/// The query fails.
pub async fn job_openings(pool: &MySqlPool, now: NaiveDateTime) -> sqlx::Result<i64> {
    sqlx::query_scalar(platform::jobs::COUNT).bind(now).fetch_one(pool).await
}

/// `GET dashboard/home/learner/summary/`.
pub async fn summary(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    let (pool, id) = (&st.core.pool, user.id());
    let now = Utc::now().naive_utc();
    let (facts, links, days, meeting, jobs, snap) = tokio::try_join!(
        async { facts(pool, id, now).await.map_err(ApiError::from) },
        async { users::role_links(pool, id).await.map_err(ApiError::from) },
        async { streak::approved_days(pool, id).await.map_err(ApiError::from) },
        async { next_meeting(pool, id, now).await.map_err(ApiError::from) },
        async { job_openings(pool, now).await.map_err(ApiError::from) },
        st.boards.get(),
    )?;
    let Some(facts) = facts else { return Err(super::user_not_found()) };
    let wallet = karma::wallet_key(facts.karma, facts.wallet_updated, facts.wallet_created);
    let rank = karma::rank(&snap, id, wallet, &links);
    let out = Summary::new(&facts, rank, streak_days(&days, now.date()), meeting, jobs);
    Ok(envelope::ok_with(&Message::general(FETCHED), &out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parts_go_where_django_put_them() {
        let t = chrono::NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(9, 30, 0).unwrap();
        let facts = Facts { karma: Some(40), weekly_karma: 7, active_circles: 2, ..Facts::default() };
        let meeting = MeetingRow {
            id: "m".into(),
            circle_id: "c".into(),
            circle_name: "Circle".into(),
            title: "Talk".into(),
            meet_time: t,
            duration: 45,
            meet_link: None,
        };
        let out = serde_json::to_value(Summary::new(&facts, Some(3), 4, Some(meeting), 9)).unwrap();
        assert_eq!(
            out,
            json!({
                "stats": {"weekly_karma": 7, "total_karma": 40, "rank": 3, "active_circles": 2, "streak_days": 4},
                "next_meeting": {"id": "m", "circle_id": "c", "circle_name": "Circle", "title": "Talk",
                    "starts_at": "2026-12-25T09:30:00+00:00", "duration_minutes": 45, "meeting_link": null,
                    "rsvp_status": "joined"},
                "quick_action_counts": {"circles": 2, "leaderboard_rank": 3, "job_openings": 9},
            })
        );
        let keys: Vec<String> = out["stats"].as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["weekly_karma", "total_karma", "rank", "active_circles", "streak_days"]);
    }

    #[test]
    fn no_wallet_no_rank_no_meeting() {
        let out = serde_json::to_value(Summary::new(&Facts::default(), None, 0, None, 0)).unwrap();
        assert_eq!(out["stats"]["total_karma"], 0);
        assert_eq!(
            (&out["stats"]["rank"], &out["quick_action_counts"]["leaderboard_rank"]),
            (&json!(null), &json!(null))
        );
        assert_eq!(out["next_meeting"], json!(null));
    }
}
