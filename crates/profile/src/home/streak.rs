//! `GET dashboard/home/learner/streak/` (`home/views.py::LearnerStreakAPIView`)
//! and the streak the learner summary shows (`_streak_payload`).
//!
//! A day counts when the learner has an appraiser-approved karma log created
//! on it, as a UTC date ([ADR 0026](../../../../docs/adr/0026-days-and-months-stay-utc.md)).
//! The streak is the run of consecutive counted days that ends today or
//! yesterday, and 0 when the newest counted day is older (W3-ENH-11: Django
//! counted back from the newest day however old, and counted days with only
//! pending or rejected logs). Like Django, only the [`MAX_DAYS`] newest days
//! are read, so a streak shows at most that many.

use axum::extract::State;
use axum::response::Response;
use chrono::{NaiveDate, Utc};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult, Message};
use serde::Serialize;
use sqlx::MySqlPool;

use crate::ProfileState;

/// The newest counted days read (Django's `[:30]`).
pub const MAX_DAYS: u32 = 30;

/// The success line of `learner/streak/`.
pub const FETCHED: &str = "Learner streak fetched successfully";

/// Covered by `idx_karma_activity_log_user_karma` (user, created, approved, karma).
const DAYS: &str = "SELECT DISTINCT DATE(k.created_at) AS day FROM karma_activity_log k
    WHERE k.user_id = ? AND k.appraiser_approved = 1
    ORDER BY day DESC LIMIT ?";

/// The [`MAX_DAYS`] newest UTC dates with an approved karma log of
/// `user_id`, newest first, each once.
///
/// # Errors
/// The query fails.
pub async fn approved_days(pool: &MySqlPool, user_id: &str) -> sqlx::Result<Vec<NaiveDate>> {
    sqlx::query_scalar(DAYS).bind(user_id).bind(MAX_DAYS).fetch_all(pool).await
}

/// The run of consecutive days in `days` (newest first, each once) that
/// ends `today` or the day before; 0 when the newest day is older. Days
/// after `today` (a clock ahead of this server's) are skipped.
///
/// ```
/// use chrono::NaiveDate;
/// use profile::home::streak::streak_days;
/// let d = |day| NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
/// assert_eq!(streak_days(&[d(25), d(24), d(22)], d(25)), 2);
/// assert_eq!(streak_days(&[d(24), d(23)], d(25)), 2, "yesterday still counts");
/// assert_eq!(streak_days(&[d(23), d(22)], d(25)), 0, "lapsed");
/// assert_eq!(streak_days(&[], d(25)), 0);
/// ```
pub fn streak_days(days: &[NaiveDate], today: NaiveDate) -> u32 {
    let mut days = days.iter().copied().skip_while(|d| *d > today).peekable();
    let Some(&newest) = days.peek() else { return 0 };
    if today.signed_duration_since(newest).num_days() > 1 {
        return 0;
    }
    let mut expected = Some(newest);
    let mut run = 0;
    for day in days {
        if Some(day) != expected {
            break;
        }
        run += 1;
        expected = day.pred_opt();
    }
    run
}

/// The `learner/streak/` answer, in Django's key order. Dates are
/// `YYYY-MM-DD`, despite the `_at` name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Streak {
    /// [`streak_days`].
    pub streak_days: u32,
    /// The newest counted day, or `null`.
    pub last_activity_at: Option<String>,
    /// The counted days read, newest first.
    pub activity_dates: Vec<String>,
}

impl Streak {
    /// The answer for counted `days` (newest first) on `today`.
    ///
    /// ```
    /// use chrono::NaiveDate;
    /// let d = |day| NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
    /// let s = profile::home::streak::Streak::new(&[d(24), d(20)], d(25));
    /// assert_eq!((s.streak_days, s.last_activity_at.as_deref()), (1, Some("2026-12-24")));
    /// assert_eq!(s.activity_dates, ["2026-12-24", "2026-12-20"]);
    /// ```
    pub fn new(days: &[NaiveDate], today: NaiveDate) -> Self {
        Self {
            streak_days: streak_days(days, today),
            last_activity_at: days.first().map(ToString::to_string),
            activity_dates: days.iter().map(ToString::to_string).collect(),
        }
    }
}

/// `GET dashboard/home/learner/streak/`.
pub async fn streak(State(st): State<ProfileState>, user: AuthUser) -> ApiResult<Response> {
    let pool = &st.core.pool;
    let (active, days) = tokio::try_join!(platform::db::is_active(pool, user.id()), approved_days(pool, user.id()))?;
    if !active {
        return Err(super::user_not_found());
    }
    let out = Streak::new(&days, Utc::now().date_naive());
    Ok(envelope::ok_with(&Message::general(FETCHED), &out))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use proptest::prelude::*;

    fn day(offset: i64) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 3, 1).unwrap() + chrono::Duration::days(offset)
    }

    /// Newest first, each once, at most `MAX_DAYS`, as the query returns them.
    fn as_read(set: &BTreeSet<i64>) -> Vec<NaiveDate> {
        set.iter().rev().take(MAX_DAYS as usize).map(|&o| day(o)).collect()
    }

    /// The rule stated plainly over a set: start at today, else yesterday,
    /// and walk back while the day is in the set.
    fn model(read: &[NaiveDate], today: NaiveDate) -> u32 {
        let has = |d: NaiveDate| read.contains(&d);
        let Some(mut at) = [Some(today), today.pred_opt()].into_iter().flatten().find(|d| has(*d)) else {
            return 0;
        };
        let mut run = 0;
        while has(at) {
            run += 1;
            at = at.pred_opt().unwrap();
        }
        run
    }

    proptest! {
        #[test]
        fn matches_the_plain_rule(set in proptest::collection::btree_set(0i64..80, 0..60), today in 0i64..90) {
            let read = as_read(&set);
            prop_assert_eq!(streak_days(&read, day(today)), model(&read, day(today)));
        }

        #[test]
        fn never_longer_than_the_days_read(set in proptest::collection::btree_set(0i64..80, 0..60), today in 0i64..90) {
            let read = as_read(&set);
            let n = streak_days(&read, day(today));
            prop_assert!(n as usize <= read.len());
            prop_assert!(n <= MAX_DAYS);
        }
    }

    #[test]
    fn today_and_yesterday_edges() {
        assert_eq!(streak_days(&[day(10)], day(10)), 1, "only today");
        assert_eq!(streak_days(&[day(9)], day(10)), 1, "only yesterday");
        assert_eq!(streak_days(&[day(8)], day(10)), 0, "two days ago lapses");
        assert_eq!(streak_days(&[day(10), day(8)], day(10)), 1, "a gap ends the run");
        assert_eq!(streak_days(&[day(9), day(8), day(7)], day(10)), 3);
    }

    #[test]
    fn days_after_today_are_skipped() {
        assert_eq!(streak_days(&[day(11), day(10), day(9)], day(10)), 2);
        assert_eq!(streak_days(&[day(12), day(11)], day(10)), 0);
    }

    #[test]
    fn month_and_year_boundaries_are_consecutive_days() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        assert_eq!(streak_days(&[d(2027, 1, 1), d(2026, 12, 31), d(2026, 12, 30)], d(2027, 1, 1)), 3);
        assert_eq!(streak_days(&[d(2028, 3, 1), d(2028, 2, 29)], d(2028, 3, 2)), 2, "leap day");
    }

    #[test]
    fn the_answer_lists_what_was_read() {
        let empty = Streak::new(&[], day(5));
        assert_eq!(empty, Streak { streak_days: 0, last_activity_at: None, activity_dates: vec![] });
        let s = Streak::new(&[day(5), day(4)], day(5));
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::json!({
                "streak_days": 2, "last_activity_at": "2026-03-06", "activity_dates": ["2026-03-06", "2026-03-05"],
            })
        );
    }
}
