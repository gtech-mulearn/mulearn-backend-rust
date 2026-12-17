//! `GET karma-feed/`: last month's top user and top college by approved karma.
//!
//! Django (`KarmaFeedAPI`) grouped the "college" by every organization link a
//! user had (companies and communities too, plus a `null` group for users with
//! none), counted multi-org users twice and used naive local time. Here the
//! college side follows the monthly college board's rule: College
//! organizations only, each (user, college) link counted once, UTC month.
//!
//! The month's totals are read with one range scan, then ranked in memory:
//! grouping in SQL made MySQL walk the whole log in `user_id` order (8–28 s on
//! 50k users), which hit the statement timeout.

use std::collections::{HashMap, HashSet};

use axum::extract::State;
use axum::response::Response;
use bytes::Bytes;
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use platform::envelope::{json_bytes, success_bytes};
use platform::{ApiError, ApiResult};
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::ProfileState;

/// First day of last month and of this month.
///
/// ```
/// use chrono::NaiveDate;
/// let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
/// assert_eq!(profile::feed::last_month(d(2026, 1, 15)), (d(2025, 12, 1), d(2026, 1, 1)));
/// ```
pub fn last_month(today: NaiveDate) -> (NaiveDate, NaiveDate) {
    let this = today.with_day(1).unwrap_or(today);
    let prev = this.pred_opt().unwrap_or(this).with_day(1).unwrap_or(this);
    (prev, this)
}

/// A user's approved karma for the month.
pub type Total = (String, i64);

/// A distinct (user id, college id, college title) link.
pub type CollegeLink = (String, String, String);

/// The month's leaders, before names are looked up.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Leaders {
    /// Top non-suspended user and their karma.
    pub user: Option<(String, i64)>,
    /// Top college title and its karma.
    pub college: Option<(String, i64)>,
}

/// Picks the top user (highest total, then lowest id, suspended users skipped)
/// and the top college (highest summed total over its linked users, then
/// lowest college id). Links must be distinct per (user, college).
///
/// ```
/// use std::collections::HashSet;
/// use profile::feed::{leaders, Leaders};
/// let totals = vec![("u1".to_string(), 30), ("u2".to_string(), 50)];
/// let links = vec![("u1".into(), "c1".into(), "CET".into()), ("u2".into(), "c2".into(), "GEC".into()),
///                  ("u1".into(), "c2".into(), "GEC".into())];
/// let out = leaders(&totals, &links, &HashSet::from(["u2".to_string()]));
/// assert_eq!(out, Leaders { user: Some(("u1".into(), 30)), college: Some(("GEC".into(), 80)) });
/// ```
pub fn leaders<S: std::hash::BuildHasher>(
    totals: &[Total],
    links: &[CollegeLink],
    suspended: &HashSet<String, S>,
) -> Leaders {
    let user = totals
        .iter()
        .filter(|(id, _)| !suspended.contains(id))
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(id, karma)| (id.clone(), *karma));

    let by_user: HashMap<&str, i64> = totals.iter().map(|(id, k)| (id.as_str(), *k)).collect();
    let mut by_college: HashMap<&str, (&str, i64)> = HashMap::new();
    for (user_id, college_id, title) in links {
        if let Some(k) = by_user.get(user_id.as_str()) {
            by_college.entry(college_id.as_str()).or_insert((title.as_str(), 0)).1 += k;
        }
    }
    let college = by_college
        .into_iter()
        .max_by(|a, b| a.1.1.cmp(&b.1.1).then_with(|| b.0.cmp(a.0)))
        .map(|(_, (title, karma))| (title.to_owned(), karma));
    Leaders { user, college }
}

async fn month_totals(pool: &MySqlPool, start: NaiveDateTime, end: NaiveDateTime) -> sqlx::Result<Vec<Total>> {
    // NO_MERGE keeps the month filter as a range scan on created_at.
    sqlx::query_as(
        "SELECT /*+ NO_MERGE(m) */ m.user_id, CAST(SUM(m.karma) AS SIGNED)
         FROM (SELECT user_id, karma FROM karma_activity_log
               WHERE appraiser_approved = 1 AND created_at >= ? AND created_at < ?) m
         GROUP BY m.user_id",
    )
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
}

async fn college_links(pool: &MySqlPool) -> sqlx::Result<Vec<CollegeLink>> {
    sqlx::query_as(
        "SELECT DISTINCT l.user_id, o.id, o.title FROM user_organization_link l
         JOIN organization o ON o.id = l.org_id AND o.org_type = 'College'",
    )
    .fetch_all(pool)
    .await
}

async fn suspended(pool: &MySqlPool) -> sqlx::Result<HashSet<String>> {
    let ids: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM `user` WHERE suspended_at IS NOT NULL OR suspended_by IS NOT NULL")
            .fetch_all(pool)
            .await?;
    Ok(ids.into_iter().map(|(id,)| id).collect())
}

async fn build_feed(pool: &MySqlPool, start: NaiveDateTime, end: NaiveDateTime) -> sqlx::Result<Value> {
    let (totals, links, suspended) =
        tokio::try_join!(month_totals(pool, start, end), college_links(pool), suspended(pool))?;
    let top = leaders(&totals, &links, &suspended);
    let (full_name, muid, karma) = match top.user {
        Some((id, karma)) => {
            let row: Option<(String, String)> = sqlx::query_as("SELECT full_name, muid FROM `user` WHERE id = ?")
                .bind(&id)
                .fetch_optional(pool)
                .await?;
            let (name, muid) = row.unzip();
            (name, muid, karma)
        }
        None => (None, None, 0),
    };
    let (name, college_karma) = top.college.map_or((None, 0), |(t, k)| (Some(t), k));
    Ok(json!({
        "top_user": {"karma": karma, "full_name": full_name, "muid": muid},
        "top_college": {"karma": college_karma, "name": name},
    }))
}

/// `GET karma-feed/`. Cached per month for an hour, one build at a time.
pub async fn karma_feed(State(st): State<ProfileState>) -> ApiResult<Response> {
    let (start, end) = last_month(Utc::now().date_naive());
    let pool = st.core.pool.clone();
    let bytes: Bytes = st
        .karma_feed
        .try_get_with(start.format("%Y-%m").to_string(), async move {
            let feed = build_feed(&pool, start.and_time(NaiveTime::MIN), end.and_time(NaiveTime::MIN))
                .await
                .map_err(anyhow::Error::from)?;
            success_bytes(&feed).map_err(anyhow::Error::from)
        })
        .await
        .map_err(|e| ApiError::internal(anyhow::anyhow!("karma feed: {e}")))?;
    Ok(json_bytes(axum::http::StatusCode::OK, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, k: i64) -> Total {
        (id.into(), k)
    }
    fn l(u: &str, c: &str) -> CollegeLink {
        (u.into(), c.into(), format!("title-{c}"))
    }

    #[test]
    fn last_month_crosses_years() {
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
        assert_eq!(last_month(d(2026, 3, 31)), (d(2026, 2, 1), d(2026, 3, 1)));
        assert_eq!(last_month(d(2026, 1, 1)), (d(2025, 12, 1), d(2026, 1, 1)));
    }

    #[test]
    fn empty_month_has_no_leaders() {
        assert_eq!(leaders(&[], &[l("u1", "c1")], &HashSet::new()), Leaders::default());
    }

    #[test]
    fn ties_go_to_the_lowest_id() {
        let totals = [t("b", 10), t("a", 10)];
        let links = [l("a", "c2"), l("b", "c1")];
        let out = leaders(&totals, &links, &HashSet::new());
        assert_eq!(out.user, Some(("a".into(), 10)));
        assert_eq!(out.college, Some(("title-c1".into(), 10)));
    }

    #[test]
    fn suspended_users_cannot_top_but_still_count_for_their_college() {
        let totals = [t("s", 99), t("a", 5)];
        let out = leaders(&totals, &[l("s", "c1"), l("a", "c2")], &HashSet::from(["s".to_string()]));
        assert_eq!(out.user, Some(("a".into(), 5)));
        assert_eq!(out.college, Some(("title-c1".into(), 99)));
    }

    #[test]
    fn users_without_a_college_and_colleges_without_karma_are_ignored() {
        let totals = [t("a", 7)];
        let out = leaders(&totals, &[l("x", "c9")], &HashSet::new());
        assert_eq!(out.user, Some(("a".into(), 7)));
        assert_eq!(out.college, None);
    }
}
