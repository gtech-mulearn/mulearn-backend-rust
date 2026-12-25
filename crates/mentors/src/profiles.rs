//! Mentor profiles as the roster, the mentor's own profile and the public
//! profile show them (Django `MentorDetailSerializer`,
//! `MentorPublicDetailSerializer` and `build_rating_map`,
//! serializers.py:604-797).
//!
//! A page of profiles takes three queries whatever its size: the
//! applications of every mentor on it and the two rating aggregates.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use platform::sql::fetch_in;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use crate::rows::{self, AppRow};

/// One `user_mentor` row with its user.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MentorRow {
    /// `user_mentor.id`.
    pub id: String,
    /// `user_id`.
    pub user_id: String,
    /// `user.full_name`.
    pub user_full_name: String,
    /// `user.muid`.
    pub muid: String,
    /// `about`.
    pub about: Option<String>,
    /// `expertise`.
    pub expertise: Option<String>,
    /// `hours`.
    pub hours: Option<String>,
    /// `is_active`.
    pub is_active: bool,
    /// `created_at`.
    pub created_at: Option<NaiveDateTime>,
    /// `updated_at`.
    pub updated_at: Option<NaiveDateTime>,
}

/// `SELECT … FROM` of [`MentorRow`] (aliases `m`, `u`).
pub const MENTOR_SELECT: &str = "SELECT m.id, m.user_id, u.full_name AS user_full_name, u.muid, m.about, \
     m.expertise, m.hours, m.is_active = 1 AS is_active, m.created_at, m.updated_at \
     FROM user_mentor m JOIN `user` u ON u.id = m.user_id";

/// A mentor's combined rating: mentee ratings of the sessions they ran and
/// company feedback on their company sessions, weighted by count.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rating {
    /// The weighted average; none without ratings.
    pub average: Option<f64>,
    /// Ratings counted.
    pub count: i64,
}

/// `_combine_ratings`: two `(average, count)` pools weighted by count.
///
/// ```
/// use mentors::profiles::{Rating, combine};
/// assert_eq!(combine((Some(4.0), 2), (Some(1.0), 1)), Rating { average: Some(3.0), count: 3 });
/// assert_eq!(combine((None, 0), (None, 0)), Rating { average: None, count: 0 });
/// ```
pub fn combine(sessions: (Option<f64>, i64), company: (Option<f64>, i64)) -> Rating {
    let count = sessions.1 + company.1;
    if count == 0 {
        return Rating::default();
    }
    let weighted = sessions.0.unwrap_or(0.0) * sessions.1 as f64 + company.0.unwrap_or(0.0) * company.1 as f64;
    Rating { average: Some(weighted / count as f64), count }
}

/// Mentee ratings on sessions each user ran (as their MENTOR link).
const SESSION_RATINGS: &str = "SELECT m.user_id, CAST(AVG(e.rating) AS DOUBLE), COUNT(e.id) \
     FROM mentorship_session_user_link e \
     JOIN mentorship_session_user_link m ON m.session_id = e.session_id AND m.participant_role = 'MENTOR' \
     WHERE e.participant_role = 'MENTEE' AND e.rating IS NOT NULL AND m.user_id IN ({ids}) GROUP BY m.user_id";

/// Company feedback on each user's company sessions.
const COMPANY_RATINGS: &str = "SELECT l.user_id, CAST(AVG(f.rating) AS DOUBLE), COUNT(f.id) \
     FROM company_feedback f JOIN mentorship_session_user_link l ON l.session_id = f.entity_id \
     JOIN mentorship_session s ON s.id = l.session_id \
     WHERE f.interaction_type = 'SESSION' AND l.participant_role = 'MENTOR' AND s.session_type = 'COMPANY_SESSION' \
     AND l.user_id IN ({ids}) GROUP BY l.user_id";

/// The rating of each user in `user_ids` (lower-cased keys), in two queries.
///
/// # Errors
/// A failed query.
pub async fn ratings(conn: &mut MySqlConnection, user_ids: &[String]) -> sqlx::Result<HashMap<String, Rating>> {
    let sessions: Vec<(String, Option<f64>, i64)> = fetch_in(&mut *conn, SESSION_RATINGS, &[], user_ids).await?;
    let company: Vec<(String, Option<f64>, i64)> = fetch_in(&mut *conn, COMPANY_RATINGS, &[], user_ids).await?;
    let pools = |rows: Vec<(String, Option<f64>, i64)>| -> HashMap<String, (Option<f64>, i64)> {
        rows.into_iter().map(|(u, a, c)| (u.to_lowercase(), (a, c))).collect()
    };
    let (s, c) = (pools(sessions), pools(company));
    Ok(user_ids
        .iter()
        .map(|u| {
            let k = u.to_lowercase();
            let r = combine(s.get(&k).copied().unwrap_or((None, 0)), c.get(&k).copied().unwrap_or((None, 0)));
            (k, r)
        })
        .collect())
}

/// Which applications a profile lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// The roster and the mentor themselves: every application.
    Full,
    /// Anyone signed in: approved applications, no review notes.
    Public,
}

/// The `MentorDetailSerializer` shape of each row, in order.
///
/// # Errors
/// A failed query.
pub async fn details(
    conn: &mut MySqlConnection,
    mentors: &[MentorRow],
    audience: Audience,
) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<String> = mentors.iter().map(|m| m.user_id.clone()).collect();
    let status = (audience == Audience::Public).then_some(crate::model::APPROVED);
    let apps = rows::apps_of(conn, &ids, status).await?;
    let rated = ratings(conn, &ids).await?;
    let mut by_user: HashMap<String, Vec<&AppRow>> = HashMap::new();
    for a in &apps {
        by_user.entry(a.user_id.to_lowercase()).or_default().push(a);
    }
    Ok(mentors
        .iter()
        .map(|m| {
            let key = m.user_id.to_lowercase();
            let shown: Vec<Value> = by_user
                .get(&key)
                .map(|list| {
                    list.iter()
                        .map(|a| if audience == Audience::Public { a.public_json() } else { a.profile_json() })
                        .collect()
                })
                .unwrap_or_default();
            let r = rated.get(&key).copied().unwrap_or_default();
            json!({
                "id": m.id,
                "user_full_name": m.user_full_name,
                "muid": m.muid,
                "about": m.about,
                "expertise": m.expertise,
                "hours": m.hours,
                "applications": shown,
                "avg_rating": r.average,
                "rating_count": r.count,
                "created_at": m.created_at.map(drf_datetime),
                "updated_at": m.updated_at.map(drf_datetime),
            })
        })
        .collect())
}

/// The profile of `user_id`, if they have one.
///
/// # Errors
/// A failed query.
pub async fn by_user(conn: &mut MySqlConnection, user_id: &str) -> sqlx::Result<Option<MentorRow>> {
    let sql = format!("{MENTOR_SELECT} WHERE m.user_id = ? ORDER BY m.created_at, m.id LIMIT 1");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(user_id).fetch_optional(conn).await
}

/// The profile with id `id`, if there is one.
///
/// # Errors
/// A failed query.
pub async fn by_id(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<MentorRow>> {
    let sql = format!("{MENTOR_SELECT} WHERE m.id = ?");
    sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_optional(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratings_weigh_each_pool_by_its_count() {
        assert_eq!(combine((Some(5.0), 1), (None, 0)), Rating { average: Some(5.0), count: 1 });
        assert_eq!(combine((None, 0), (Some(2.0), 4)), Rating { average: Some(2.0), count: 4 });
        let r = combine((Some(3.0), 3), (Some(5.0), 1));
        assert_eq!((r.average, r.count), (Some(3.5), 4));
    }
}
