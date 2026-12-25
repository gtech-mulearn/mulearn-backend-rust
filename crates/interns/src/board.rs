//! The intern leaderboard (Django `leaderboard/scoring.py` `ranked_members`,
//! `with_profile_pics`; `leaderboard/leaderboard_views.py`
//! `InternLeaderboardAPI`, `InternLeaderboardMeAPI`).
//!
//! Ranked: current rows of people who hold a verified Intern or Intern Lead
//! link (F-Q3, W4-INT-7), inside their tenure today in India, not INACTIVE,
//! and not suspended (W4-INT-24). Intern karma is the sum of a person's
//! `intern_karma_activity_log` rows, all time. Order: karma, then name in the
//! column's collation, then id (Django left equal names in index order,
//! W4-INT-24). Pages are cut in SQL; a rank is the row's position.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use chrono::NaiveDate;
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, ok};
use platform::media::Picture;
use platform::pagination::query_last;
use platform::py;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::member::HOLDS_MEMBER_ROLE;
use crate::{InternsState, access};

/// One ranked member.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Ranked {
    /// `user.id`.
    pub user_id: String,
    /// The name.
    pub full_name: Option<String>,
    /// The μID.
    pub muid: String,
    /// `ACTIVE`, `AT_RISK` or `ON_LEAVE`.
    pub status: String,
    /// The team's id.
    pub team_id: String,
    /// The team's name.
    pub team_name: String,
    /// The team's code.
    pub team_code: String,
    /// Intern karma, all time.
    pub karma: i64,
    /// 1 for the most karma.
    pub rank: i64,
}

impl Ranked {
    /// The `ranked_members` row: `{user_id, full_name, muid, status, team,
    /// guild (the team name, deprecated), karma, rank}`.
    pub fn json(&self) -> Value {
        json!({
            "user_id": self.user_id,
            "full_name": self.full_name,
            "muid": self.muid,
            "status": self.status,
            "team": {"id": self.team_id, "name": self.team_name, "code": self.team_code},
            "guild": self.team_name,
            "karma": self.karma,
            "rank": self.rank,
        })
    }

    /// The overview's top-three row: [`Self::json`] without `muid` and
    /// `status`.
    pub fn top_json(&self) -> Value {
        let all = self.json();
        let keys = ["user_id", "full_name", "team", "guild", "karma", "rank"];
        Value::Object(keys.iter().map(|k| ((*k).to_owned(), all[*k].clone())).collect())
    }
}

/// Every ranked row, numbered, as a derived table (binds: today twice).
fn ranked_sql() -> String {
    format!(
        "SELECT b.*, CAST(ROW_NUMBER() OVER (ORDER BY b.karma DESC, b.full_name, b.user_id, b.link_id) AS SIGNED) AS `rank` \
         FROM (SELECT m.id AS link_id, m.user_id, u.full_name, u.muid, m.intern_status AS status, tm.id AS team_id, \
         tm.name AS team_name, tm.code AS team_code, \
         CAST(COALESCE((SELECT SUM(k.karma) FROM intern_karma_activity_log k WHERE k.user_id = m.user_id), 0) AS SIGNED) AS karma \
         FROM user_intern_team_link m JOIN `user` u ON u.id = m.user_id JOIN intern_teams tm ON tm.id = m.team_id \
         WHERE m.is_current = 1 AND m.join_date <= ? AND m.end_date >= ? AND m.intern_status <> 'INACTIVE' \
         AND {} AND {HOLDS_MEMBER_ROLE}) b",
        platform::active_user!()
    )
}

/// How many people are ranked today.
///
/// # Errors
/// A failed query.
pub async fn count(pool: &MySqlPool, today: NaiveDate) -> sqlx::Result<i64> {
    let sql = format!("SELECT COUNT(*) FROM ({}) r", ranked_sql());
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(today).bind(today).fetch_one(pool).await
}

/// The ranked rows from `start` (0-based), at most `limit` of them.
///
/// # Errors
/// A failed query.
pub async fn page(pool: &MySqlPool, today: NaiveDate, start: u64, limit: u64) -> sqlx::Result<Vec<Ranked>> {
    let sql = format!("SELECT * FROM ({}) r ORDER BY r.`rank` LIMIT ? OFFSET ?", ranked_sql());
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(today).bind(today).bind(limit).bind(start).fetch_all(pool).await
}

/// `user_id`'s best row, if ranked.
///
/// # Errors
/// A failed query.
pub async fn of(pool: &MySqlPool, today: NaiveDate, user_id: &str) -> sqlx::Result<Option<Ranked>> {
    let sql = format!("SELECT * FROM ({}) r WHERE r.user_id = ? ORDER BY r.`rank` LIMIT 1", ranked_sql());
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(today).bind(today).bind(user_id).fetch_optional(pool).await
}

/// The leaderboard's own pager: `page` (from 1) and `page_size` (1 to
/// 100, default 10), read with Python's `int()`.
///
/// ```
/// use interns::board::pager;
/// assert_eq!(pager(None), Some((1, 10)));
/// assert_eq!(pager(Some("page=0&page_size=500")), Some((1, 100)));
/// assert_eq!(pager(Some("page=3&page_size=0")), Some((3, 1)));
/// assert_eq!(pager(Some("page=x")), None);
/// assert_eq!(pager(Some("page_size=")), None);
/// ```
pub fn pager(raw: Option<&str>) -> Option<(i128, i128)> {
    let read = |key: &str, default: i128| query_last(raw, key).map_or(Some(default), |v| py::int(&v));
    let (page, size) = (read("page", 1)?, read("page_size", 10)?);
    Some((page.max(1), size.clamp(1, 100)))
}

/// The pagination object for `count` rows at `page` of `size`.
///
/// ```
/// let p = interns::board::pagination(25, 2, 10);
/// assert_eq!(p, serde_json::json!({"count": 25, "totalPages": 3, "isNext": true, "isPrev": true, "nextPage": 3}));
/// assert_eq!(interns::board::pagination(0, 1, 10)["nextPage"], serde_json::Value::Null);
/// ```
pub fn pagination(count: i64, page: i128, size: i128) -> Value {
    let count = i128::from(count);
    let start = (page - 1).saturating_mul(size);
    let end = start.saturating_add(size);
    json!({
        "count": count as i64,
        "totalPages": ((count + size - 1) / size) as i64,
        "isNext": end < count,
        "isPrev": start > 0,
        "nextPage": (end < count).then(|| (page + 1) as i64),
    })
}

/// `GET leaderboard/`: a page of the ranking with profile pictures.
pub async fn leaderboard(
    State(st): State<InternsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    access::board(&st, &user).await?;
    let (page_no, size) = pager(raw.as_deref()).ok_or_else(|| ApiError::bad("page and page_size must be numbers."))?;
    let today = st.ist_today();
    let total = count(&st.core.pool, today).await?;
    let start = (page_no - 1).saturating_mul(size);
    let rows = if start < i128::from(total) {
        page(&st.core.pool, today, start as u64, size as u64).await?
    } else {
        Vec::new()
    };
    let pictures = st.core.media.urls(Picture::Profile, rows.iter().map(|r| r.user_id.clone()).collect()).await;
    let data: Vec<Value> = rows
        .iter()
        .zip(pictures)
        .map(|(r, pic)| {
            let mut v = r.json();
            v["profile_pic"] = json!(pic);
            v
        })
        .collect();
    Ok(ok(&json!({"data": data, "pagination": pagination(total, page_no, size)})))
}

/// `GET leaderboard/me/`: the caller's rank and karma.
pub async fn me(State(st): State<InternsState>, user: AuthUser) -> ApiResult<Response> {
    access::board(&st, &user).await?;
    let row = of(&st.core.pool, st.ist_today(), user.id())
        .await?
        .ok_or_else(|| ApiError::bad("Not found in leaderboard."))?;
    Ok(ok(&json!({"rank": row.rank, "karma": row.karma})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> Ranked {
        Ranked {
            user_id: "u".into(),
            full_name: Some("A".into()),
            muid: "a@mulearn".into(),
            status: "ACTIVE".into(),
            team_id: "t".into(),
            team_name: "Backend".into(),
            team_code: "BKN".into(),
            karma: 7,
            rank: 1,
        }
    }

    #[test]
    fn rows_keep_djangos_keys_and_order() {
        let keys: Vec<String> = row().json().as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["user_id", "full_name", "muid", "status", "team", "guild", "karma", "rank"]);
        let top: Vec<String> = row().top_json().as_object().unwrap().keys().cloned().collect();
        assert_eq!(top, ["user_id", "full_name", "team", "guild", "karma", "rank"]);
        assert_eq!(row().json()["guild"], "Backend");
    }

    #[test]
    fn the_ranking_is_verified_unsuspended_and_tie_broken() {
        let sql = ranked_sql();
        assert!(sql.contains("ORDER BY b.karma DESC, b.full_name, b.user_id, b.link_id"));
        assert!(sql.contains("COALESCE(u.suspended_at, u.suspended_by) IS NULL"));
        assert!(sql.contains("l.verified = 1"));
        assert!(sql.contains("m.intern_status <> 'INACTIVE'"));
    }

    #[test]
    fn far_pages_neither_overflow_nor_point_further() {
        let p = pagination(5, i128::MAX, 100);
        assert_eq!(
            (p["isNext"].clone(), p["isPrev"].clone(), p["nextPage"].clone()),
            (json!(false), json!(true), Value::Null)
        );
        assert_eq!(pagination(10, 1, 10)["isNext"], json!(false));
        assert_eq!(pagination(11, 1, 10)["totalPages"], json!(2));
    }
}
